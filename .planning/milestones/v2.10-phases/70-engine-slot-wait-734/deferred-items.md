# Phase 70: deferred items

## From Plan 70-04 (2026-12-26)

### D70-04-1: open flake in `e2e_eng03_a_big_chunk_write_hands_back_parks_completes_and_reads_back` (owner item)

- status: acknowledged
- Close note (v2.10, 2027-01-02): the flake is fixed in the test rig. The open parts stay with the owner: #843 and D70-04-2.
- Test: `crates/slicefs/src/patient_wait_tests.rs`, the ENG-03 case-2 e2e test.
- Seen 2 times in 88 runs of the whole `patient_wait_tests` module (4 module processes in parallel). Seen 0 times in 48 runs of the test alone (8 in parallel).
- Run 1: the parked write got `Error(5)` (EIO) at 216 s. The park log says "the chunk store stayed busy for 206.0 s (19 new tries)". Each try handed back at 10 s with "the chunk store waited 10 s for a free upload slot of a pack".
- Run 2: the parked write did not reply in 240 s of the clock (`ManualClock::advance_until` limit).
- Both failures are in virtual time, not at a real-time bound. After the disk is free (150 s), no upload of the store ends for 60 s, and both large slots stay full. The cause is not known.
- Commits `71883767` and `cbb92b6b` add the store state to the failure text (progress, busy counts, the failed flag, the hold flag, the held writes with their thread names, the waits of the clock). The next failure gives this state.
- This plan changed the helpers of this test (`Helpers::start_waiting`: no hand-back, commit `eab32ca7`). It is not known if the flake comes from that change or was there before.

**Outcome (2026-12-26): the cause is in the test rig, not in the product. Fixed in the rig.**

- Cause: the slow backend of the rig (`SlowBackend` in `patient_wait_tests.rs`) makes a pack write slow in virtual time only with its hold. After the hold, the real write (`SharedDir::write`: a temporary file, a lock file, a rename) runs on the upload threads of the store. The `ManualClock` does not track these threads, so the test moved the clock while the real write ran. With 4 or 6 test processes in parallel, the write on the disk took seconds of real time (one sample shows `rename`; others show open, mkdir, pwrite and close). In one run the clock moved 66 s in about 2.5 s of real time. No upload ended in that virtual time, so the parked write got EIO at its 60 s stall limit. In the "no reply in 240 s" runs, the uploads ended, but too far apart in virtual time.
- Evidence (temporary instrumentation, removed; 6 failures in a loop with 6 processes in parallel):
  - The 2 failures on the old rig with no instrumentation show only "hold false; held writes: 0" at the reply.
  - In the 3 EIO runs, from 150 s to the EIO the same two large packs stay busy, both upload threads are alive and not idle, the queue is empty, and no write is in the hold.
  - In the 3 "no reply" runs, uploads end after 150 s, but far apart in virtual time (for example one at t0 + 194 s and one at t0 + 241 s).
  - A thread sample (macOS `sample`, 1 s, after the failure) shows the upload threads in `SharedDir::write` (`rename`, `open`, `mkdir`, `pwrite`, `close`, or the disk gate `Stages::enter`), and in the "no reply" runs also idle in `Core::serve`.
  - The flight state of the EIO runs (packs busy only while their upload threads write) and the result of the fix show that the slot count, the wake of the slot wait and the uploads of the product are correct.
- The helpers change of `eab32ca7` is not the cause: the busy packs are the last puts of the helpers, and they are in real uploads. A run before `eab32ca7` is not possible: the test was ignored before that commit.
- Fix (test code only): `SlowBackend::before_write` gives a track of the clock ("a pack write of the slow backend") after the hold, and `SlowPacks::write` and `write_shared` keep it until the inner write returns. Now the clock waits for each pack write outside the hold, so such a write takes no virtual time, as the rig means. No assert changed.
- New guard test: `rig_a_pack_write_on_a_slow_disk_holds_the_clock_until_it_ends`. The inner backend (a `MemShared` with `hold_writes`) keeps the write, and another thread calls `advance`. The test reads the clock when the clock lists the write as not settled, or when the advance ended. Red on the old rig ("the clock moved to 1s while a pack write ran on the disk"), green with the fix. Mutations M25a, M25b, M25c and M25d (no track in `write`, in `write_shared`, in `before_write`; a track that shows a wait) are each red in 3 of 3 runs. Log: `D70-04-1-mutations.log`.
- E2E experiment (not committed): the big-chunk test with a slow disk from 150 s. Old rig: 7 of 10 runs gave the D70-04-1 failure text (EIO at 216 s, progress 6). Fixed rig: 20 of 20 runs passed.
- Loops of the whole `patient_wait_tests` module. This test failed 0 times in 328 runs on the fixed rig. The module is not green: `g839_...` (D70-04-2) failed in 24 of the 328 runs. With 6 processes in parallel, this test failed in 6 of 19 rounds before the fix and in 0 of 20 rounds after it. With 4 in parallel, 0 failures in 160 runs is weaker evidence (2 failures in 120 runs before).

| Binary | Parallel | Module runs | Failures of this test | Failures of `g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move` (D70-04-2) | Loop |
|---|---|---|---|---|---|
| old rig (HEAD `4c2cb57a`) | 4 | 120 | 2 (both in one round, at the same wall time) | 2 | done |
| old rig with instrumentation (the flight state and a sample at a failure) | 6 | 114 | 6 (3 EIO, 3 no reply) | 17 | done |
| fixed rig | 4 | 160 | 0 | 3 | done |
| fixed rig | 6 | 120 | 0 | 16 | done |
| fixed rig, final form of the guard test | 4 | 48 | 0 | 5 | done |

- Open (owner decision): one smaller window stays, and only product code can close it. When a put seals a large pack, the job waits in the queue until an upload thread starts its write. In that time the thread has no track, and the clock can move. To fail a test, this wake latency must be about 2 s of real time. A product fix can give the upload threads a track on the store clock, as the retry park does with `has_work`.
- Open (owner decision): D70-04-2. In the same loops the g839 test failed in 13% to 15% of the module runs with 6 processes in parallel (17 of 114, 16 of 120) (see D70-04-2).
- ENG-03: the cause of the flake of its case-2 e2e test is found and fixed in the rig. The owner decides if ENG-03 is complete.

### D70-04-2: real-time event bounds under heavy load (report only)

These tests failed once each at a real-time bound when the machine ran two or four test processes at the same time. Each one passed when it ran alone and in loops. This plan did not change them.

- `store_host::tests::a_commit_with_no_ref_is_refused_while_several_roots_are_mounted`: "the request got an answer: Timeout" (a 30 s real-time bound of a ctl request). A commit cut took 16 s in that run. It ran while the gates script ran the `slicefs-cli` tests. 5 of 5 runs alone passed.
- `patient_wait_tests::g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move`: "no event: the commit waits for the gate (no new reader gets in)" (`rt::EVENT`, 10 s), with 4 module processes in parallel.
  - 2026-12-26 (the D70-04-1 loops, see the table there): this test failed 2 times in 120 module runs with 4 in parallel on the old rig, 3 in 160 with 4 in parallel on the fixed rig, and 17 in 114 and 16 in 120 with 6 in parallel. The texts: "no event: ..." at the 10 s bound (`patient_wait_tests.rs:60`), and "the commit ran: Err(Timeout)" (`rt::within`, 10 s, `patient_wait_tests.rs:1071`). The D70-04-1 fix does not touch this test.
- `patient_wait_tests::e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` (69-01): "no event: the helpers fill both upload slots again" (10 s), then "the parked write completed at 60.8s, before the disk was free at 150s". This was in a full `slicefs --lib` run alone. 32 runs of the test alone (8 in parallel) passed. Commit `8f8019ad` adds the held writes and the clock waits to the failure text of that event wait.
  status: acknowledged

## From Plan 70-06 (2026-12-26)

### D70-06-1: the pre-wait of the big-chunk cut is for the large kind first (report only)

- The `WINDOW` loop (D-08) waits for a free large slot before its first copy ("at first: large"). The cut does not know the size of its chunk before the copy.
- The supported profiles allow a chunk below `large_object_min` (1 MiB by default) in this path. `ChunkProfile::new` accepts each power-of-two profile with `min < avg < max <= 16 MiB`, for example 256 KiB/1 MiB/4 MiB. A window above 1 MiB goes through `WINDOW`, and its first chunk can be from 256 KiB. Such a chunk is not a large object, but the first pre-wait waits for a large slot.
- The profiles of the owner (1/4/16 MiB, and 1/2/4 MiB in the tests) do not have this case: each chunk of the `WINDOW` path is at least 1 MiB, so each one is a large object.
- In the same way, a chunk that is already in the store (a dedup hit) waits for a free large slot before its try finds the hit.
- In both cases the wait ends by the rule of the slot wait (a free large slot, the stall, the hand-back). No data is lost. The rule "at first: large" is not changed (plan rule).
  status: acknowledged

### D70-06-2: an error of a background upload goes to the next try of the cut (report only)

- With background uploads (the default), the error of a failed upload stays in `Flight::failed`, and the next put or flush of the writer gives it once (#801). `try_put` checks it as `put` does.
- A waiting cut takes the failed pack and uploads it again (the claim step of D-08). Its next try then gives the kept error, so this write fails, and the pack is durable.
- The plain `put` of `store_in` does the claim in its wait, after its own check, so there the next put gets the error. The rule "the next put or flush gives the error" is the same.
- The test of the claim step (`a_big_chunk_cut_uploads_a_failed_large_pack_again_and_ends`) thus uploads on the threads of the puts (`background_uploads: false`), where the error goes to the put whose upload failed.
- Guard on the default tuning (commit `cfbead09`): `with_background_uploads_a_cut_that_uploads_a_failed_pack_again_gets_the_kept_error_once`. The cut takes the failed pack and uploads it again with no move of the clock. It then gets the kept error (not the busy result), the pack reads back, and a new cut of the same data stores the file. With no claim step, the test is red (the cut waits until the stall).
  status: acknowledged
