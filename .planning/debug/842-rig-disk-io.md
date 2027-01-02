---
status: awaiting_human_verify
trigger: "#842 row 2: patient_wait_tests::g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move fails at the 10 s real-time limit (\"no event: the commit waits for the gate (no new reader gets in)\" or \"the commit ran: Err(Timeout)\") in about 5 of 30 runs of the whole module, 6 processes at once, on a loaded machine, with no fault injection. Row 3 (e2e_a_parked_write...) failed once in 18 runs with injected delays."
created: 2026-12-27T16:00:00Z
updated: 2026-12-27T17:45:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: awaiting_human_verify
---

## Current Focus

hypothesis: "CONFIRMED: the rigs of patient_wait_tests keep their store on the real disk. A step that a test bounds by the 10 s real-time watchdog (rt::EVENT) includes a pack or value write of the store: a temporary file, a rename, and (rig()) an fsync. On a loaded machine one such write takes more than 10 s (stack samples: the thread sits in the kernel in rename or in F_FULLFSYNC). The watchdog then fails the test. The cause is in the test rigs, not in the product."
next_action: "owner review of fix/842-patient-wait-flake (pushed, no PR by instruction)"
bug_class: test rig on real time (real disk I/O inside a real-time event bound)

## Symptoms

expected: each event that a test of the module waits for comes at once (the test clock is a ManualClock; real time is only a watchdog)
actual: under load, g839_the_end_of_a_commit... fails at a 10 s event bound; rarely the e2e tests fail at a 10 s event bound too
errors: |
  no event: the commit waits for the gate (no new reader gets in)   (patient_wait_tests.rs rt::until)
  the commit ran: left Err(Timeout), right Ok(Ok(true))             (rt::within on the commit thread)
  no event: a held upload ended: ... not settled: [loop a pack write of the slow backend ...]   (row 3)
  close() did not return Ok after the hold ended: Err(Timeout)     (e2e_eng02_close_of_the_mount_front..., seen during this work)
reproduction: the whole patient_wait_tests module, 30 runs, 6 processes at once, load average 200 to 600 (other work on the machine)
started: seen since 2026-12-26 (Phase 70); the rigs are older

## Eliminated

- hypothesis: "a race with the test clock (the class of #851 and #853)"
  evidence: "g839_the_end_of_a_commit... does not move the clock (it asserts the clock is still at 0). The failing bound is real time."
  timestamp: 2026-12-27T16:05:00Z

- hypothesis: "the commit thread does not get CPU (scheduling under load)"
  evidence: "experiment build: the commit thread printed its start 90 to 118 us after the spawn in each of 8 failed runs"
  timestamp: 2026-12-27T16:20:00Z

- hypothesis: "a lock or the pause hook holds the commit before the gate"
  evidence: "stack samples (below): in each of the 7 samples whose commit thread was read, that thread is in a pack write of the directory backend, not in a lock wait"
  timestamp: 2026-12-27T16:20:00Z

## Evidence

- timestamp: 2026-12-27T16:00:00Z
  checked: baseline, develop d147f979, the module 30 runs, 6 at once, load average about 600
  found: "10 of 30 runs failed: g839_the_end_of_a_commit... 7 (5 at 'the commit waits for the gate', 2 at 'the commit ran: Err(Timeout)'); three e2e tests 3 ('the helpers fill both upload slots again', 'the holder step reached its I/O phase', 'the flush ended at 61s')"
  implication: the failure is easy to show on this machine

- timestamp: 2026-12-27T16:15:00Z
  checked: |
    experiment build (not committed): at the end of a failed rt::until or rt::within the test ran
    `/usr/bin/sample <pid> 2` on its own process. 30 runs, 6 at once.
  found: |
    First run: 8 of 30 failed, each in g839_the_end_of_a_commit... (7 at "the commit waits for the gate", 1 at "the commit ran").
    The commit thread was read in 2 of these samples (the files of the other 6 were removed before they were read):
      "the commit waits for the gate":  commit_timer::commit (commit_timer.rs:104, fs.content().sync()) -> ChunkStore::sync
                             -> Writer::flush -> Core::upload -> SharedDir::write -> rename / File::sync_all (fcntl F_FULLFSYNC);
                             227 samples of the thread: 147 + 6 in rename, 74 in sync_all
      "the commit ran: Err(Timeout)":   commit_timer::commit (:127) -> commit_cut_finish_outcome -> DictMetadataStore::finish_inner
                             -> ChunkStore::sync -> ... -> SharedDir::write -> rename
    Another test thread of the same process was in rig() -> Writer::open -> swap_sure -> SharedDir swap -> rename.
    Second run (the same binary, 17:59, load average about 130 to 175): 9 of 30 failed, 5 in g839 ("the commit waits for the
    gate"). The commit thread was read in each of the 5 samples: each one at commit_timer.rs:104 in SharedDir::write, in rename.
  implication: "CONFIRMED: real disk I/O (rename in the kernel, and fsync) inside the 10 s event bound. The commit syncs the store before the gate (#108) and after its cut; rig() used chunk_store::engine::dir_store (FileSync::Full)."

- timestamp: 2026-12-27T18:05:00Z
  checked: the second sampling run above, the other failures (old rig)
  found: |
    2 runs failed at "no event: the helpers ended" (e2e_eng02_a_release_that_waits_for_a_slot..., e2e_eng02_close_of_the_mount_front...;
    #842 comment 2), 2 at "the helpers fill both upload slots again". In both "helpers ended" samples, 18 and 24 threads of the process
    (upload threads, helper threads, lease-renew, test threads) are in SharedDir pack writes or value swaps, most of them in rename.
  implication: the "helpers ended" failures of #842 have the same cause: the helpers write packs and values on the disk

- timestamp: 2026-12-27T16:25:00Z
  checked: fault injection (experiment builds, not committed): a sleep of 11 s at the start of SharedDir::write (pack writes of a directory store), env EXP_SLOW_PACK_WRITE
  found: |
    g839_the_end_of_a_commit... alone, 6 at once:  old rig 6 of 6 fail ("no event: the commit waits for the gate"); RAM rig 0 of 6
    e2e_a_parked_write... alone, 6 at once:        old rig 6 of 6 fail with both texts of row 3
                                                   ("no event: a held upload ended ... not settled: [loop a pack write of the slow backend ...]",
                                                   then "the parked write completed at 60.8s ..."); slow backend in RAM 0 of 6
  implication: a slow disk write is enough for both texts; with the store in RAM the tests do not wait on the disk

- timestamp: 2026-12-27T16:50:00Z
  checked: the module, 30 runs, 6 at once, with only the pack writes of the slow backend in RAM (values still on disk)
  found: "1 of 30 failed: e2e_eng02_close_of_the_mount_front_wakes_a_waiting_put_and_the_committed_data_reads_back, 'close() did not return Ok after the hold ended: Err(Timeout)'. Writer::close writes the lease value (swap_sure on the values of the store)."
  implication: value writes on the disk are in a 10 s bound too

- timestamp: 2026-12-27T17:10:00Z
  checked: fault injection: a sleep of 11 s in SharedDir::swap, remove and remove_if, only on the thread "the close of the test", env EXP_SLOW_VALUE_WRITE; e2e_eng02_close_of_the_mount_front... alone, 3 at once
  found: "slow backend with packs in RAM, values on disk: 3 of 3 fail with the same text ('close() did not return Ok after the hold ended'); packs and values in RAM: 0 of 3"
  implication: "CONFIRMED for the values: the slow backend must keep its values in RAM too"

- timestamp: 2026-12-27T17:45:00Z
  checked: A/B under load, the module 30 runs, 6 at once; old and new test binary in turn, load average printed at each start
  found: |
    see the table in "Resolution"
  implication: the fix removes the failures of the module at the same load

## Resolution

root_cause: |
  Test rig defect, not a product defect. The rigs of patient_wait_tests kept the store on the real disk:
  - rig() used chunk_store::engine::dir_store (packs and values in a directory, fsync on).
  - SlowBackend (the e2e mounts) used DirBackend with FileSync::Skip (no fsync, but a temporary file and a rename for each pack and value write).
  A commit syncs the store before it asks for the gate and again after its cut; a front close writes its lease value; an upload
  writes a pack while the track of the slow backend holds the test clock. The tests bound these steps with rt::EVENT (10 s of real
  time), which is only a watchdog for events that come at once. On a loaded machine one rename or fsync took more than 10 s.
  The product makes these writes on purpose (#108: the sync before the gate; the lease release at close), and a slow disk only makes
  them slow; no wrong result was seen.

fix: |
  crates/slicefs/src/patient_wait_tests.rs (tests only):
  - rig(): the store is `storage_engine::Store::new(mem, mem, <tmp>/scratch)` on a `storage::mem_shared::MemShared` (packs and values
    in RAM), on the same ManualClock. `Rig` keeps the `MemShared` (`mem`) and the temporary directory (`dir`).
  - SlowBackend: a `MemShared` (`mem`) that every connect of the store gets as its packs (under SlowPacks, which keeps the hold and
    the PACK_WRITE track) and as its values. Only the scratch folder and the empty lock files of the directory backend stay on the disk.
  - New rig tests: `rig_a_commit_writes_its_packs_to_ram_not_to_the_disk` (a commit of rig() puts packs in RAM and no file outside the
    scratch folder) and `rig_the_slow_backend_writes_its_packs_and_values_to_ram_not_to_the_disk` (the seed of a slow mount puts its packs
    in RAM and no pack or value file in the store directory).
  No time limit changed, no retry, no ignore.

verification: |
  A/B, the whole module, 30 runs each, 6 processes at once, the two binaries in turn (old = develop d147f979):

  | Run | Load average at start | Old: failed runs | New: failed runs |
  |---|---|---|---|
  | baseline | about 600 | 10 of 30 (g839 7) | - |
  | A/B 1, round 1 (rig() only) | 275 / 110 | 4 of 30 (g839 3) | 0 of 30 |
  | A/B 1, round 2 (rig() only) | 97 / 141 | 7 of 30 (g839 6) | 0 of 30 |
  | A/B 2, round 1 (rig() + slow backend packs) | 340 / 477 | 8 of 30 (g839 8) | 1 of 30 (eng02 close: values, see Evidence) |
  | A/B 2, round 2 (rig() + slow backend packs) | 513 / 491 | 6 of 30 (g839 6) | 0 of 30 |
  | A/B 3, round 1 (final) | 290 / 274 | 2 of 30 (g839 1) | 0 of 30 |
  | A/B 3, round 2 (final) | 206 / 106 | 2 of 30 (g839 2) | 0 of 30 |
| final, 60 runs alone, while `cargo test -p slicefs` ran | 148 | - | 0 of 60 |

  Over all A/B rounds of the old binary: 29 of 180 runs failed, 26 of them in g839_the_end_of_a_commit.... The final fix: 0 of 120
  (A/B 3 and the extra run). The rig()-only step: 0 of 60. With the slow backend packs (but not values) in RAM: 1 of 60 (the values
  failure that led to the last step).
  In A/B 3 a module run (6 at once) took 28 to 82 s on the old rig and 17 to 27 s on the new rig. Alone on the new rig: 4.4 s.

  Fault injection (above): 6 of 6, 6 of 6 and 3 of 3 red on the old rigs; 0 of 6, 0 of 6, 0 of 3 on the new rigs.

  Mutations (842-rig-disk-io-mutations.log): M1 rig() back to dir_store -> rig_a_commit... red; M2 slow backend packs back to the
  directory -> rig_the_slow_backend... red; M3 slow backend values back to the directory -> rig_the_slow_backend... red.

  Gates on the final tree (d80ed93d): cargo +1.100.0 clippy --workspace --all-targets -D warnings: clean; `cargo test -p slicefs`
  in three runs (one command hit the 590 s limit of a foreground command after the lib tests): lib 827 passed, every integration
  target and the doc tests passed;
  storage-inventory --gate 0; time-inventory --gate 0; fault-ledger --strict 0.

not_shown: |
  - Row 1 of #842 (store_host::tests::a_commit_with_no_ref_is_refused_while_several_roots_are_mounted, a 30 s ctl limit) is not in
    this module and was not looked at.
  - Row 3 (e2e_a_parked_write...) is shown by fault injection only: its natural rate is too low for the A/B runs to show it.
  - Disk I/O that stays in the converted rigs was not measured under load: the scratch folder (temporary files of the writer), the
    `local/` home of a mount (branch log, write log), and the empty lock files of the directory backend.
  - s04_a_failed_start_sets_the_own_stop_flag keeps a store on the disk (a plain App); it has no rt:: bound, so it was not changed.
  - The e2e tests of this module no longer run the pack and value code of the directory backend. Other tests cover that backend.
  - Linux (Docker) was not run; the change is in test code that is the same on both systems.
  - The rig fix of PR #850 (SlowBackend::wait_in_hold counts under the hold lock) is not on develop; this branch does not include it.
  - Other test modules that bound real disk writes by a real-time limit were not audited.

why_not_virtual_time: |
  The 10 s bounds of rt:: are watchdogs, and they stay real time: they bound events that come at once in a passing run, so a broken
  test fails and does not hang. The defect was that real disk I/O, which has no bound in real time, ran inside such an event. The
  rest of each test already runs on the ManualClock. With the store in RAM the event is CPU work only, and the watchdog is a
  watchdog again.
