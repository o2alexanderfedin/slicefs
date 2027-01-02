---
status: awaiting_human_verify
trigger: "GitHub issue #907: snapshot_tags_tests: all 13 tests ran over 60 s and the watchdog stopped them (Linux Docker, once), branch gsd/phase-71-busy-store at b61701cc"
created: 2026-12-30T19:15:00Z
updated: 2026-12-30T19:55:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: awaiting_human_verify
---

## Current Focus

reasoning_checkpoint:
  hypothesis: "The real time of snapshot_tags_tests follows the disk: each test makes 45-127 full syncs (and renames that wait behind syncs on the volume), so under disk load all 13 tests slow down together; no in-process wait is shared"
  confirming_evidence:
    - "red step: 45-127 syncs on each test thread (sum about 920)"
    - "6 copies of the unchanged file at once: 80-88 s each, 6-10 tests per copy over 60 s; stacks only in fcntl/rename/pwrite/open, 0 frames of slot_turn/flush_turn/reserve/proven_dead/take_branch"
    - "38-run plain stress loop: no hang; the only slow run (78 s) overlapped the disk load"
  falsification_test: "6 copies of the Skip build at once also take minutes (refuted: 4 s each)"
  fix_rationale: "FileSync::Skip for every opener of the test folders removes the file's own syncs, its own disk load and its wait for its own syncs (the #463/#728 rule); a guard keeps it so"
  blind_spots: "The Linux hang itself was not captured with stacks; the Linux A/B was not run (run.sh has no mode for one metadata test file). On macOS, a full-sync storm of OTHER processes on the same APFS volume still stalls rename of the Skip build (65 s under 6 old copies)"
  candidate_causes:
    - "code: a shared lock / condvar / slot wait in one process (eliminated)"
    - "environment: disk sync latency of the Docker VM under host load (supported)"
    - "config: SLICEFS_IO_* pools on in the container (eliminated: not set)"
  and_gate: "yes: full syncs in the tests AND a disk under load; either alone does not stop the file"
next_action: owner check; optional Linux A/B of base vs fix under a host disk storm

## Symptoms

expected: snapshot_tags_tests passes in 2-5 s
actual: in one Linux Docker run (load 70-90) all 13 tests printed "has been running for over 60 seconds"; then 8 tests passed (8 dots after the warnings), and the 120 s watchdog aborted the process with 5 tests still running (SIGABRT, exit 101)
errors: "test X has been running for over 60 seconds" x13; process didn't exit successfully (signal: 6, SIGABRT)
reproduction: scripts/docker-linux-test/run.sh all on b61701cc, once; a rerun passed in 2.39 s
started: seen once, 2026-12 on b61701cc (PR #893)

## Eliminated

- hypothesis: the 13 tests share one hang in the process (a lock, a condvar, a slot wait of Phase 71, a process-wide pool)
  evidence: no untimed wait is shared by tests of different folders (code review of HANDLES, Stages, tasks pools, slot_turn/flush_turn, journal, lease waits); in 38 plain runs and 13 loaded runs the samples show only disk calls and 0 frames of slot_turn, flush_turn, reserve, proven_dead, take_branch; the symptom comes back with disk load alone
  timestamp: 2026-12-30T19:31:00Z

- hypothesis: the tasks pools (SLICEFS_IO_MIB) are on in the container, so Ticket::take is a shared untimed recv
  evidence: run.sh and the Dockerfile set no SLICEFS_IO_* variable
  timestamp: 2026-12-30T19:23:00Z

## Evidence

- timestamp: 2026-12-30T19:15:00Z
  checked: the failed log 71-18-linux-b61701cc-snapshot-tags-flake.log, lines 260-277
  found: after the 13 warnings there are 8 dots, then the abort. The watchdog message itself is not in the captured log (stderr of the test binary is in the log but the eprintln of the watchdog is missing; quiet mode)
  implication: the tests were not all stuck forever: 8 of 13 finished between 60 s and 120 s. Either a very slow progress (disk) or a shared wait that let go after more than 60 s

- timestamp: 2026-12-30T19:20:00Z
  checked: process-wide state in the code paths of the tests (storage SharedDir HANDLES, disk::Stages, storage-engine tasks::CPU/READ, codecs BIG_OUT, chunk-store sync ranks, writer slot waits, ManualClock)
  found: HANDLES is held only for a map lookup (no I/O). Stages is one per SharedDir (one per store folder, so one per test). tasks pools are off by default (SLICEFS_IO_MIB=0, reserve gives None). Slot waits (slot_turn/flush_turn) are bounded by slot_stall (60 s) and end Busy, which would fail a test (an F), not pass it. The metadata changes of Phase 71 are error mappings (busy_or), no retry loop. No untimed wait shared by tests of different folders.
  implication: no in-process lock or wait is shared by the 13 tests

- timestamp: 2026-12-30T19:16:00Z
  checked: macOS timings on the host at load 90-110 (32 cores): parallel run, serial run, single tests
  found: parallel (13 threads) 12.5-14 s; --test-threads=1 23.9 s; one test alone 1.2-2.3 s. 13 parallel tests give only a 2x speed-up.
  implication: the tests share one serial resource: the disk

- timestamp: 2026-12-30T19:17:00Z
  checked: `sample` of a normal parallel run (3 s at 4 s into the run)
  found: top of stack: semaphore_timedwait 29134 (the 13 watchdog threads and the main thread), __fcntl 10903 (F_FULLFSYNC, from File::sync_all <- SharedDir::sync_dir and others), __rename 5000, pwrite 3057, __open 2771, __unlinkat 2199. No __psynch_cvwait / __psynch_mutexwait at >= 5.
  implication: the test threads spend their time in disk syscalls, most in full syncs; no thread waits on a lock or a condvar of another test. The real time of the file follows the sync latency of the disk

- timestamp: 2026-12-30T19:18:00Z
  checked: the project rule for tests in temporary folders (storage/src/local.rs FileSync doc; slicefs-cli/tests/common/mod.rs manual_app doc; issues #463, #728)
  found: FileSync::Skip exists "for a test whose store is in a temporary folder"; manual_app says "With full syncs ... under a high disk load the tests of this clock took 20 times longer and passed the watchdog (#463, #728)". snapshot_tags_tests uses dir_store (FileSync::Full) and StoreIo::open_on (dir_store + DirHome::new = Full)
  implication: the same class of failure as #463/#728; this file was not moved to Skip

- timestamp: 2026-12-30T19:23:00Z
  checked: run.sh RUN array and Dockerfile; Tuning defaults; ChunkStore::close; journal waits; direct sync calls
  found: no SLICEFS_IO_* / SLICEFS_DISK_* / TMPDIR / tmpfs in the container (so /tmp is the overlay on the VM disk, fsync is real; the tasks pools stay off). expire 15 min, renew 30 s, poll 2 s, slot_stall 60 s: a dead-lease wait would be 15 min (not 60-120 s) and the tests open each branch once, so no take_branch watch. Journal waits are per journal, at most 2 ms (Gather) and 200 ms (try_lock_brief). Every disk sync of storage, storage-engine, chunk-store, metadata goes through FileSync (local.rs:58/69)
  implication: items that could hold all tests at once are eliminated; FileSync::Skip covers every sync of the tests

- timestamp: 2026-12-30T19:25:00Z
  checked: 6 copies of the unchanged binary at the same time (plus the stress loop), host load 57-66
  found: each copy took 80-88 s (one copy alone: 13 s, so about 6.5x). In every copy 6-10 of the 13 tests printed "has been running for over 60 seconds", and all passed. Sample of copy 1 at 40 s: top of stack __rename 17614, __fcntl 7292, pwrite 1706, __open 1199; 0 frames of slot_turn, flush_turn, reserve, proven_dead, take_branch, wait_slot; __psynch_mutexwait 2 samples of ~30000; no __psynch_cvwait
  implication: the symptom of #907 (all tests of the file over 60 s at the same time, then some pass) is made by disk load alone, with less CPU load than in the Linux run. A little more disk load passes the 120 s watchdog. Phase 71 waits are not in the stacks

- timestamp: 2026-12-30T19:28:00Z
  checked: plain stress loop of the unchanged binary on macOS, host load 44-75 (32 cores)
  found: 38 runs, 38 passed. 37 runs took 12.4-16 s. Run 29 (it overlapped the 6-copy run) took 78 s, 5 tests printed the 60 s line; its sample at 40 s: __rename 12797, __fcntl 3070, the only condvar wait (__psynch_cvwait 761) is the ManualClock pump of a_deleted_name... in settle (its own test). No hang.
  implication: no shared hang in 38 runs; slow runs come with disk load

- timestamp: 2026-12-30T19:29:00Z
  checked: red step: Guard (watchdog + count of storage::syncs_on_this_thread at drop) with FileSync::Full
  found: 13 of 13 tests fail; disk syncs on the test thread: 45 (look_tag_of_a_pin_is_taken) to 127 (a_deleted_name_stays_taken_in_its_grace_time), sum about 920
  implication: each test waits for 45-127 full syncs in sequence; at 0.5-1 s per sync under load that is 25-130 s per test

- timestamp: 2026-12-30T19:30:00Z
  checked: green step: SYNC = FileSync::Skip for every opener (dir_store_with, StoreIo::open_on_with with DirHome::with_sync)
  found: 13 of 13 pass, 0 syncs, 0.22 s (was 12.5-14 s) at host load 60
  implication: with no other disk load the file no longer waits for the disk

- timestamp: 2026-12-30T19:31:00Z
  checked: A/B on macOS: 6 copies of the old binary (an F_FULLFSYNC storm on the same APFS volume) and the new binary at the same time; sample of the new binary at 4 s
  found: the new binary took 65.6 s and 64.5 s in two tries (13 tests, several over 60 s). Its sample: __rename 33384 (about 11 test threads), pwrite 1359, __unlinkat 1019, __open 1001; no __fcntl, no condvar wait
  implication: on macOS a full-sync storm of OTHER processes on the same volume also stalls rename (APFS metadata), so Skip does not make the file immune to that load on a macOS host. Skip removes the file's own 920 syncs (its own load and its own wait). Whether a Linux guest rename stalls the same way is not measured

- timestamp: 2026-12-30T19:38:00Z
  checked: correction of the 19:29 implication, and a control of 6 copies of the Skip build at once
  found: under load the old binary waits more in __rename than in __fcntl (17614 vs 7292; 12797 vs 3070): the renames wait behind the full syncs on the volume, so "N syncs x latency" is not the whole cost. The Skip build alone: 6 copies at once take 4 s each (old: 80-88 s), no 60 s line. In the 19:31 A/B the Skip run ended when the old copies ended (5 + 65.6 s vs 71-72 s), and the next run took 0.58 s: it was held by the storm of the other processes, not doing 65 s of work
  implication: the file's own syncs are the load that slows it (the files do not stall each other with Skip); a storm of other processes on the same macOS volume still holds its renames

## Resolution

root_cause: "snapshot_tags_tests opened every store with FileSync::Full (dir_store, StoreIo::open_on with DirHome::new), so each test made 45-127 full disk syncs and its real time followed the disk. Under disk load of the host all 13 tests slowed down together (they share the disk, not a lock); a little more load passed the 120 s watchdog. Phase 71 code is not involved."
fix: "StoreIo::open_on_with(root, branch, sync); open_on keeps Full. The tests use FileSync::Skip for every opener of a test folder, and the watchdog of each test is a guard that checks at its drop that the test thread made no disk sync."
oracle_type: derived (a sync count on the test thread, not elapsed time)
verification:
  red: "13 of 13 fail with Full (45-127 syncs each)"
  green: "13 of 13 pass, 0 syncs, 0.21 s (was 12.5-14 s)"
  parallel_control: "6 copies at once: 4 s each (was 80-88 s, 6-10 tests over 60 s)"
  mutants: "M1 no with_sync on the journal home: guard 6-13 syncs, unit test 5 -> red; M2 dir_store in place of dir_store_with: guard 25-47 syncs, unit test 20 -> red"
  regression: "cargo test -p metadata: 0 failures; clippy -p metadata --tests: clean; time-inventory --gate: exit 0"
  not_covered: "Linux A/B not run; on macOS a full-sync storm of other processes still stalls rename of the Skip build (65 s)"
  guardrail_verdict: accepted
files_changed: [crates/metadata/src/store_io.rs, crates/metadata/tests/snapshot_tags_tests.rs]
same_exposure: "metadata/tests/names_tests.rs and commit_view_tests.rs use StoreIo::open_on (Full) too; not changed here"
