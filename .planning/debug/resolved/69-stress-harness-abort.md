---
status: resolved
trigger: "Root-cause and fix a once-seen abort in the SliceFS stress harness: in the full Linux suite (run.sh test, log scratchpad/linux69.log ~1495-1505) slicefs-cli --test stress_harness died with SIGABRT after 5 ignored + 5 passed tests, no panic text (--quiet). Alone it passed 2 times and 60 times in a loop. Leading hypothesis (verify, do not assume): 9d1846ad (69-04) put the harness commit on retry_busy; a busy commit pauses on the ManualClock, nobody advances it, stall_watchdog aborts and its eprintln is lost under libtest capture."
created: 2026-12-25
updated: 2026-12-25
---

## Current Focus

hypothesis: CONFIRMED as a mechanism, INFERRED for the original abort (its line was lost, so the window that fired in the original run was never seen; the mechanism reproduced under a heavier load than the original). AND of two causes. (1) `common::new_fs_on` opened the journal of every default-suite run with `DirHome::new` (FileSync::Full) although the App of the run (`manual_app`) says FileSync::Skip, so the store setup, each commit pass and each per-op log append made real disk syncs; on the manual clock the setup and a pass hold every worker, so under host disk load such a window ran 30 s and more with no step, and `stall_watchdog` (30 s in the timed runs) aborted a run that made progress. (2) The watchdog printed with `eprintln!` on a thread that inherits the libtest output capture, so the abort lost the line: SIGABRT with no text.
test: done: load A/B (A 20/20 binary runs abort, B 0/21; windows 20-40 s -> <= 0.55 s), red/green no-sync assert, red/green child-process watchdog-line test, mutations M1-M3 kill
expecting: done: the full Linux suite (run.sh test) is green on 951454d3 (EXIT 0; stress_harness 7 passed, 6 ignored)
next_action: none. Accepted by the orchestrator 2026-12-25: full Linux suite green on 951454d3; coverage trade and the per-thread sync count accepted (reversible); the latent manual-clock pause went to the Phase 71 criteria
bug_class: Mandelbug (load-dependent latency of disk syncs; the code path is deterministic)

reasoning_checkpoint:
  hypothesis: "The abort is stall_watchdog: a run window with no step (setup, a commit pass that holds all workers on the manual clock, or a handler call) waited >= 30 s for journal disk syncs that the run should not make (its App says Skip); the line was lost to the libtest capture."
  confirming_evidence:
    - "Only stall_watchdog can abort the default suite with no text on raw stderr (all other abort sites ruled out, see Evidence)."
    - "Under host+VM disk load the instrumented HEAD binary aborted 20 of 20 runs; the surviving line named stage Setup (13), a commit pass of 30-40 s (10), a worker call with no pass (1); busy counters and store_busy_retries 0 in every run."
    - "With only the journal sync changed to the App's Skip, the same load gave 0 of 21 aborts (210 runs) and the longest window fell from 20-40 s to 0.55 s."
    - "Every default-suite run on HEAD makes 10-67 FileSync::Full syncs (red log); 0 after the fix."
    - "The macOS suite ran beside the Linux suite and ended 7 s before the original abort (host disk load)."
  falsification_test: "If a load that aborts HEAD still aborted with the journal sync skipped, or if a busy counter or store_busy_retries were non-zero in an aborted run, the hypothesis would be wrong. Neither showed."
  fix_rationale: "The window time came from disk syncs that the run does not need (in-process, temp dir; the App already says Skip, as the in-process crash suite does, #490). Removing them removes the dependency of the windows on the host disk; the 30 s limit and the #582 progress rule stay. The raw-stderr write makes the next abort name its window."
  blind_spots: "The original line was lost, so the window that fired in the original run is not known (setup, pass and handler all fired under the test load). The test load (dd conv=fsync on the same VM filesystem + host F_FULLFSYNC) is heavier than the original (the macOS cli suite beside the Linux suite): it shows the mechanism, not the original rate. A pass or setup can still be slow from CPU load alone; under this load the longest such window was 0.55 s."
  candidate_causes:
    - "code: retry_busy pause of the harness commit on the manual clock (eliminated: no busy source reachable; counters 0)"
    - "config (test helper): new_fs_on journal FileSync::Full against the App's Skip (confirmed)"
    - "environment: host/VM disk load (the trigger; necessary, not changed)"
    - "code: a real hang of the manual clock or a lock cycle (eliminated under load: every abort line showed a pass or setup that progresses, no unsettled sleep/slice; none after the sync change in 250 loaded runs)"
    - "code (test): eprintln! of the watchdog under capture (confirmed: the reason for no text)"
  and_gate: "yes: the abort needs disk syncs in the windows AND host disk load; the missing text needs eprintln! under capture. Either fix alone leaves a defect (aborts with text, or no aborts but a mute next one)."

## Symptoms

expected: stress_harness passes in the full Linux suite as it does alone
actual: SIGABRT of the test binary after 5 ignored + 5 passed tests; no text (libtest --quiet, output captured)
errors: "process didn't exit successfully: .../stress_harness-3524146b770b97ae --quiet (signal: 6, SIGABRT: process abort signal)"
reproduction: once, in `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test`; alone 2/2 and 60/60 green
started: seen once on gsd/phase-69-waiters (2026-12-25)

## Eliminated

- hypothesis: H3 a real hang of the run (a lock cycle, a lost wake, a clock wait that nobody ends) that load makes likely
  evidence: every one of the 24 watchdog lines under load showed a window that progresses (setup, a commit pass with "not settled: loop stress commit loop has not finished its pass" that ended at ~30 s in other runs, or one worker call with the clock settled and no sleep or slice wait); with only the journal sync changed, 0 aborts in 210 harness runs under the same load and 0 in 40 loaded Linux runs after the commits.
  timestamp: 2026-12-25
- hypothesis: other abort sites (pool, mount, alloc_tune, deadlock watchdog, spike watchdog, double panic, OOM, stack overflow)
  evidence: see the first Evidence entry; none can abort the default suite with no text on raw stderr.
  timestamp: 2026-12-25

- hypothesis: H1 (leading) a harness commit meets a busy store, `retry_busy` pauses on the ManualClock, nobody moves the clock, `stall_watchdog` aborts
  evidence: (static) the busy mark is set only by `chunk_store::timed_out`, and its only engine source is `Error::Busy` at storage-engine/src/writer.rs:1953, which needs the store clock to pass `slot_wait` (Tuning::default: 10 s) inside one slot wait. In the default suite the store clock is the ManualClock; the longest run moves it 2.4 s (`run` asserts virtual_time < slot_wait), and the final commit (after the workers end) does not move it at all, so no slot wait can time out. Also, mid-run, a pause of `retry_busy` is a `wait_on_until` with an inner track in `Waiting(Some(until))`, which `unsettled()` treats as settled, so the workers' `advance(OP_TIME)` ends it. (measured) instrumented macOS run of the whole binary: busy counters all 0 and store_busy_retries 0 in all 10 runs; see the load loop below for Linux.
  timestamp: 2026-12-25

## Evidence

- timestamp: 2026-12-25
  checked: scratchpad timestamps (linux69.log 08:40:24-09:09:06; clifull.log = macOS `cargo test -p slicefs-cli` 08:47:24-09:08:59; lib.log ended 08:45:42)
  found: the macOS slicefs-cli suite ran on the same host during the Linux suite and ended 7 s before the abort; the abort window (30 s or 60 s before 09:09:06) overlaps it
  implication: the host was under heavy CPU and disk load at the abort, as in #582 (store setup took ~20 s) and commit-sync-26s-stall.md (a pre-gate sync took ~26 s in the VM)

- timestamp: 2026-12-25
  checked: the windows of `run` with no step (code): `Progress::new` to the tick after `new_fs_on` (store open + first commit); each commit pass on the manual clock (keep_going stops every worker at the deadline until the pass ends, and a commit is not a step by the #582 rule); the final commit (stop -> committer.join); verify ticks through `gated`/per piece
  found: on the manual clock every pass holds all workers for its whole real time (pre-gate sync, cut, finish, journal fsyncs); #582 made the commit "not a step" on 2026-12-13, when the runs were on real time and the workers ran beside the pre-gate sync and the finish; Phase 56 then put the runs on the manual clock, where a pass stops every worker
  implication: H2: a pass (or the store setup) that is slow in real time under load is a window with no step; at >= 30 s (timed runs) the watchdog aborts a run that makes progress

- timestamp: 2026-12-25
  checked: instrumented binary on macOS, idle host (max real gap between steps, by the stage of the step that ended it: setup, workers, final commit, verify; longest pass)
  found: by_stage max gaps setup 338-972 ms, workers 37-533 ms (= longest pass 141-594 ms), final commit 0-451 ms, verify 4-41 ms; busy counters 0, store_busy_retries 0
  implication: the gaps of the worker stage are the commit passes; the setup is the longest gap on an idle host

- timestamp: 2026-12-25
  checked: instrumented binary (watchdog line on raw stderr + stage + pass time) in Docker, 4 loops of the binary + 2 dd conv=fsync writers in the VM, and on the host 6 loops of the macOS binary + 2 F_FULLFSYNC writers (scratchpad abort69/)
  found: within the first minute 2 of 4 loops aborted (rc=134, SIGABRT) with "STRESS watchdog: no progress for 30 s ...: stage Setup; no commit pass runs; 0 passes ended" visible under -q. Other runs of the same binaries: passes of 7.3 s, 11.0 s, 20.7 s (max gap 20.8 s in the final commit), setup gaps 85-412 ms, busy counters 0, store_busy_retries 0
  implication: the abort reproduces under load. The window that fired was the store SETUP of a timed run (30 s limit), before the file system existed; passes of 20 s show the pass window is close too. A 30 s setup where other setups take 0.1-0.4 s is suspicious of a wait, not only of slow I/O: next, the clock state and the stacks in the setup

- timestamp: 2026-12-25
  checked: every process::abort site reachable from the 6 tests of the default suite of stress_harness
  found: `watchdog` (s3/s5/s6/s7, all ignored), `start_deadlock_watchdog` (only with --features deadlock-detect; run.sh test builds without it), pool/mount/fuse_callbacks aborts (no pool or mount in the harness), alloc_tune munmap failure (prints nothing, but a bad munmap is not load-dependent). A double panic or a panic in a drop during unwinding (strict_gate_catches_a_request_without_the_gate) prints "thread caused non-unwinding panic. aborting." on raw stderr, OOM and stack overflow print on raw stderr too: none of these lines is in the log.
  implication: the only abort with no text on raw stderr is `stall_watchdog` (its eprintln runs on a thread spawned by the test thread, which inherits the libtest output capture, so the line is lost at the abort). So a run of the harness had no step (setup step, handler call, end of the commit thread) for 30 s (serialize_off_target, crash_replay_matches_apply) or 60 s (short_*, model_detects_planted_bug) of real time.

- timestamp: 2026-12-25
  checked: load A/B with the same load (scratchpad abort69/run-A, run-B; summary in .planning/phases/69-patient-waiters-in-the-mount/69-HARNESS-ABORT-load-ab.log)
  found: A (HEAD + DIAG): 20 of 20 binary runs abort; lines: stage Setup 13, commit pass of 30-40 s 10, worker call with no pass 1; finished runs: setup windows up to 27.7 s, passes up to 33.3 s, final commit up to 29.5 s; busy counters 0 in all 22 finished runs and in all 11 lines that had a file system. B (A + journal sync of the App): 0 of 21 binary runs abort, 210 harness runs, longest window 0.55 s (setup 0.39, pass 0.55, final 0.25, verify 0.14); busy 0
  implication: the windows that fire are the disk syncs of the journal of new_fs_on; H1 is refuted on Linux too

- timestamp: 2026-12-25
  checked: common::new_fs_on against the product open (crates/slicefs/src/open.rs:153,209,327)
  found: the product opens the branch log with `DirHome::with_ids(..).with_sync(app.file_sync())`; the test helper used `DirHome::new(local)` (FileSync::Full) and ignored the App, whose `file_sync` is Skip for `manual_app`
  implication: the helper did not do what the composition root does; the fix is in the helper, not in the product

- timestamp: 2026-12-25
  checked: red/green and mutations (logs in the phase dir: 69-HARNESS-ABORT-red-syncs.log, -red-watchdog-line.log, -mutations.log)
  found: no-sync assert of `run` red on HEAD (10-67 syncs per run), green after e74ae579; child-process watchdog-line test red (SIGABRT, empty stderr) at 37a5294b, green after 951454d3; M1 (journal back to DirHome::new) red, M2 (eprint! again) red, M3 (no count in FileSync::all) red
  implication: both causes are pinned by tests that fail when the fix is undone

- timestamp: 2026-12-25
  checked: gates after 951454d3: macOS binary 25 runs, Linux binary 40 alone + 40 under VM load (Docker), clippy.sh, time-inventory --gate, storage + storage-engine unit tests
  found: 25/25, 40/40, 40/40; clippy ok, unsafe ok; time-inventory gate ok (fixed-wait 0, busy-wait 0, unmarked 0); 58 + 156 unit tests ok
  implication: the fix holds

- timestamp: 2026-12-25
  checked: the full Linux suite on 951454d3 (run.sh test, timeout 3500, slicefs-target-4026934643) and lock_wait_rows with --features lock-stats
  found: EXIT 0; 218 test binaries, 3577 passed, 0 failed, 33 ignored; stress_harness "7 passed; 0 failed; 6 ignored"; lock_wait_rows 4 passed
  implication: no regression; gates in 69-HARNESS-ABORT-gates.log

## Resolution

root_cause: "Inferred for the original abort (its line was lost); reproduced as a mechanism under load. Two causes (AND). (1) Test helper: common::new_fs_on opened the journal of the default-suite runs with DirHome::new (FileSync::Full), not with the FileSync::Skip of their App (manual_app), so the store setup, each commit pass and each per-op log append made real disk syncs. On the manual clock the setup and a pass hold every worker, so under host disk load (the macOS suite ran beside the Linux suite) a window with no step ran 30 s and more, and stall_watchdog (30 s for the timed runs) aborted a run that made progress. (2) The watchdog line went through eprintln! on a thread that inherits the libtest output capture, so the abort lost it. The leading hypothesis (retry_busy pause on the manual clock, 9d1846ad) is refuted: no busy source is reachable in the default suite and every counter was 0."
fix: "e74ae579: new_fs_on opens the journal with the sync of its App (open_log_with(.., app.file_sync())), as slicefs::open does. 951454d3: stall_watchdog writes its line to the process stderr (stderr().lock().write_all) before the abort; the line names the seed, the stage, the commit pass and since when, the passes, the busy counters and ManualClock::describe (37a5294b)."
verification: "red/green: 3a94dfd7 (no-sync assert of run, red 10-67 syncs) -> e74ae579 green; 37a5294b (child-process watchdog line, red: SIGABRT and empty stderr) -> 951454d3 green. Mutations M1-M3 red. Load A/B: 20/20 aborts -> 0/21. macOS binary 25/25; Linux binary 40/40 alone, 40/40 under load; clippy ok; time-inventory --gate ok; lock_wait_rows (lock-stats, the other caller of new_fs_on) 4 passed. Full Linux suite (run.sh test, slicefs-target-4026934643): EXIT 0, 218 binaries, 3577 passed, 0 failed, 33 ignored; stress_harness 7 passed, 6 ignored. Log: 69-HARNESS-ABORT-gates.log."
oracle_type: "specified (0 disk syncs for a run whose App says Skip; SIGABRT plus the exact line on the child's stderr)"
files_changed:
  - crates/storage/src/local.rs
  - crates/storage/src/lib.rs
  - crates/slicefs-cli/tests/common/mod.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - crates/storage-engine/src/manual_clock.rs
coverage_trade: "The default suite no longer makes real journal syncs: with FileSync::Skip the journal skips the fsync/fdatasync calls and, on Linux, start_writeback (storage/src/journal.rs:536, a branch only for Full). The group-commit logic of the journal (leader, waiters, cohorts, gather) still runs. Real syncs under concurrency stay covered by long_run and the spikes (new_fs, Full), scripts/safety/deadlock.sh, the crash suites and the mount tests."
sync_count_scope: "storage::syncs_on_this_thread is a thread-local count in a production crate (a process-wide thread_local, by choice: a per-thread count does not mix the parallel tests of one binary). run() counts the setup/verify, worker and commit threads only; a background thread of the store (an upload thread) is not counted, and its backend is the App's (Skip)."
latent_hazard_not_fixed: "retry_busy of the harness commit (9d1846ad): if the final commit (after the workers end) ever met a busy store, its pause would wait on a manual clock that nobody moves, until the watchdog. Not reachable in the default suite (Busy needs 10 s of virtual time inside one slot wait; the runs move the clock <= 2.4 s and the final commit not at all). Left as it is (no work before it is needed); the watchdog line would now name it (stage FinalCommit, a pass that runs, a slice wait of the commit loop)."

