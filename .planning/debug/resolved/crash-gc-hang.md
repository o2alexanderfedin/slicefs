---
status: resolved
trigger: "offline slicefs gc hangs (killed at LIM_GC=60) in the nightly crash test: kill round 49 (seed 00daf0aa05e4339b, 413 MiB) and stop round 32 (seed 2fac1703f28c229a, 287 MiB), run 47735520841 on develop ec00498"
created: 2026-12-06T19:20:00Z
updated: 2026-12-06T23:05:00Z
---

## Current Focus

hypothesis: CONFIRMED. Lease records with no journal lock (reader holds, tag writers, the collector, branch writers of ref commands) had no proof of life; a process killed by -9 left one, and collector step 2 (Collector::expire) waited Tuning::expire (15 min) for it.
reasoning_checkpoint:
  hypothesis: "offline gc hangs because Collector::expire waits 15 min for lease records of killed processes, which have no proof of life"
  confirming_evidence:
    - "gdb stack of local r3 gc: thread::sleep <- Collector::run <- collect_until <- collect <- run_rounds <- gc_with; gc state condemned=0"
    - "stuck lease records (seq 0, never renewed) are in store-crashed/lease of CI r49, CI stop r32, local r3"
    - "gc_cli test with a SIGKILLed hold child: ec00498 waits 60.5 s (= expire of the test); fix: 1.6 s"
  falsification_test: "with the fix, a crash round still shows gc=hang, or the killed-hold test still waits expire"
  fix_rationale: "gives these leases the #313 proof via a per-lease flocked lock file; the collector ends a proven-dead lease at once instead of by time"
  blind_spots: "lock files on network file systems (flock unreliable, same as #313); lock files left when another machine's collector ends a lease"
  candidate_causes:
    - "code: collector waits by time only for leases without proof (confirmed)"
    - "config: LIM_GC=60 too short / store too big (refuted: gc state condemned=0, the wait is a sleep loop, not work)"
    - "process: crash test not run on PRs; #346 enabled the engine collector in gc (confirmed, contributing)"
  and_gate: "yes: the design gap (no proof) AND #346 (gc runs the collector) AND the crash harness killing ref commands / snapshots mid-hold"
next_action: owner review of PR #358; GitHub crash run 47764473415 on head 91d636d

## Symptoms

expected: offline `slicefs gc` on the store after each round ends within 60 s
actual: `timeout -s KILL 60 slicefs gc $W/store` killed: RESULT crash-kill: FAIL round=49 reason=HANG: gc; also RESULT crash-stop: FAIL round=32 reason=HANG: gc (live=no)
errors: none, only the timeout kill (exit 137)
reproduction: nightly crash kill/stop modes, after a kill -9 / docker kill of the daemon
started: after 0bc3940 (last full nightly green); PRs #345..#355 since

## Eliminated

- hypothesis: acquire() waits for a collector thread of the killed daemon (gc state owner != 0)
  evidence: gc_interval default is 0 (cli.rs:158), the crash mount runs no collector thread; gc state in CI r49 has condemned=0 and the stack is in Collector::run, not acquire
  timestamp: 2026-12-06T19:35:00Z

## Evidence

- timestamp: 2026-12-06T19:20:00Z
  checked: job logs of run 47735520841
  found: kill round 49 time=141s with kill_after 73 s (gc ate ~60 s); stop round 32 also gc=hang, live=no, refs=13/13, store 287 MiB. Other rounds store 94..263 MiB pass.
  implication: not specific to a live ref op; not only a 413 MiB store

- timestamp: 2026-12-06T19:20:00Z
  checked: crates/storage-engine/src/collect.rs expire()/wait()/acquire(), Tuning defaults
  found: expire() waits on every lease (also readers) until it changes or is 15 min old (Tuning::expire); acquire() waits up to expire for a gc state with owner != 0
  implication: any lease of a killed process that nobody ends stalls offline gc for 15 min

- timestamp: 2026-12-06T19:31:00Z
  checked: local baseline run, kill mode, base seed e7bb64bbcbc11a0d, develop ec00498 (target/crash-base-kill)
  found: round 3 HANG step=gc (refs inflight=clone-tag, live=no). gdb stack of the gc at 46 s: thread::sleep <- Collector::run <- collect_until <- collect <- collector::run_rounds <- gc::gc_with. Single thread.
  implication: reproduces locally; gc sleeps in a wait loop of the collector (expire() or wait(), inlined in run)

- timestamp: 2026-12-06T19:36:00Z
  checked: lease and gc-state records of CI failed-r49/store and local failed-r3/store (decoded with a script)
  found: CI r49: lease 68604001.. reader=1 holds=1 seq=0 (a hold never renewed), lease 2cd29929.. writer seq=0 saw=0 (a bare tag writer), lease 39ac4524.. seq=1 saw=48 (the killed gc's own writer); gc state round=48 condemned=0. Local r3: lease 3583a4dc.. reader=1 holds=1 seq=0 (the hold of the killed `root clone --kind tag` CLI), c64af1ef.. (the killed gc's writer).
  implication: gc is in step 2 (expire(), before step 6 sets condemned). It waits Tuning::expire (15 min) for Space::Lease records of processes killed by -9: the daemon's in-flight snapshot (CI) or a CLI ref command (local). These records have no liveness proof; end_dead_leases in gc.rs ends only branch leases.

- timestamp: 2026-12-06T19:50:00Z
  checked: store-crashed/lease (the copy taken right after the kill) of CI r49, local r3, CI stop r32
  found: the stuck ids are already there: CI r49 2cd29929 (bare writer) + 68604001 (hold); local r3 3583a4dc (hold); stop r32 b6a5c86f (hold, refs journal 13/13 done)
  implication: killed processes left them, not a check step. Stop r32: the actor runs `root log` (refs.rs:813 main_target, before w.start) which holds through RefMap::log -> open_front; docker kill during it leaves the hold.

- timestamp: 2026-12-06T19:52:00Z
  checked: git history of crates/slicefs-cli/src/gc.rs; rev of the previous green nightly (run 47598050628)
  found: previous nightly tested 0bc3940, where `slicefs gc` took the store lock and printed OFF_LINE ("object collection is off ..., no object was deleted"). f01d124 (41-21, PR #346) made `slicefs gc` run the engine collector. The collector code (expire/look) is unchanged since 0bc3940.
  implication: PR #346 exposed the hang; #355 is not needed for it.

- timestamp: 2026-12-06T22:40:00Z
  checked: stop r32 hold b6a5c86f decoded with 33-byte ids against store-crashed/branch/slicefs-crash
  found: the hold holds commit 536, root 1ebc2d18.., the head of the main branch
  implication: consistent with `root log` of main (refs.rs:813 main_target), which the actor runs before each commit

- timestamp: 2026-12-06T23:00:00Z
  checked: crash runs on the fix
  found: local kill 50/50 PASS (2cd2592, seed e7bb64bbcbc11a0d; one gc ended a dead lease on a 421,721,219-byte store in ~6 s); local stop 50/50 PASS (seed 8428279ec1f683bf; r32 passes); GitHub 47748825316 (2cd2592) kill+stop 50/50; 47752224382 (4d1673b) kill+stop 50/50; 47756297244 (c2cfa1d) kill+stop 50/50
  implication: the hang is gone in both modes, also for the exact plans that failed

- timestamp: 2026-12-06T23:00:00Z
  checked: PR CI at c2cfa1d, then 91d636d
  found: c2cfa1d: 11 rehash tests saw a new empty local/leases/ folder in the rehash source; 91d636d (lock files `lease+<id>.lock` in the journal folder itself): PR CI Linux and macOS pass
  implication: lock files must not add a folder to a store that a command only reads

## Resolution

root_cause: lease records outside a branch journal (holds, tag writers, the collector, ref-command branch writers) had no proof of life; a killed process left one and Collector::expire (step 2) waited Tuning::expire (15 min); exposed by #346 (gc runs the engine collector); not caught because the crash test does not run on PRs
fix: liveness::LeaseHome + Store::lease_home (per-lease flocked lock file leases/<id>.lock, #313 digests keyed by lease id); Collector::look ends row-1 leases at once, row 2 after renew+poll; acquire takes over a proven-dead collector; CLI sets the home (content.rs); doc section "Leases with no journal"
verification: dead_leases.rs (8 tests, mutation-checked); gc_cli_tests killed-child tests front/ref (red on ec00498: 60.5 s; targeted mutation 61.3 s); rehash_tests::gc_of_a_copy... (red 60.6 s); clippy 1.100.0 clean; cargo test --workspace on host: all but one load-sensitive 2 s timing test (fails on develop too under load ~30); PR CI pass at 91d636d; crash runs: local kill/stop 50/50, GitHub 3 runs kill/stop 50/50, a 4th on 91d636d
files_changed: [crates/slicefs-cli/tests/rehash_tests.rs, crates/storage-engine/src/liveness.rs, crates/storage-engine/src/store.rs, crates/storage-engine/src/writer.rs, crates/storage-engine/src/reader.rs, crates/storage-engine/src/collect.rs, crates/storage-engine/src/conformance/model.rs, crates/slicefs-cli/src/content.rs, crates/slicefs-cli/src/store_spec.rs, crates/storage-engine/tests/dead_leases.rs, crates/slicefs-cli/tests/gc_cli_tests.rs, docs/design/storage-many-writers.md]
oracle_type: specified (gc must end within 20 s with expire 60 s; expired 1)
