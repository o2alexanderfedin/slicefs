# Phase 70: deferred items

## From Plan 70-04 (2026-12-26)

### D70-04-1: open flake in `e2e_eng03_a_big_chunk_write_hands_back_parks_completes_and_reads_back` (owner item)

- Test: `crates/slicefs/src/patient_wait_tests.rs`, the ENG-03 case-2 e2e test.
- Seen 2 times in 88 runs of the whole `patient_wait_tests` module (4 module processes in parallel). Seen 0 times in 48 runs of the test alone (8 in parallel).
- Run 1: the parked write got `Error(5)` (EIO) at 216 s. The park log says "the chunk store stayed busy for 206.0 s (19 new tries)". Each try handed back at 10 s with "the chunk store waited 10 s for a free upload slot of a pack".
- Run 2: the parked write did not reply in 240 s of the clock (`ManualClock::advance_until` limit).
- Both failures are in virtual time, not at a real-time bound. After the disk is free (150 s), no upload of the store ends for 60 s, and both large slots stay full. The cause is not known.
- Commits `71883767` and `cbb92b6b` add the store state to the failure text (progress, busy counts, the failed flag, the hold flag, the held writes with their thread names, the waits of the clock). The next failure gives this state.
- This plan changed the helpers of this test (`Helpers::start_waiting`: no hand-back, commit `eab32ca7`). It is not known if the flake comes from that change or was there before.

### D70-04-2: real-time event bounds under heavy load (report only)

These tests failed once each at a real-time bound when the machine ran two or four test processes at the same time. Each one passed when it ran alone and in loops. This plan did not change them.

- `store_host::tests::a_commit_with_no_ref_is_refused_while_several_roots_are_mounted`: "the request got an answer: Timeout" (a 30 s real-time bound of a ctl request). A commit cut took 16 s in that run. It ran while the gates script ran the `slicefs-cli` tests. 5 of 5 runs alone passed.
- `patient_wait_tests::g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move`: "no event: the commit waits for the gate (no new reader gets in)" (`rt::EVENT`, 10 s), with 4 module processes in parallel.
- `patient_wait_tests::e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` (69-01): "no event: the helpers fill both upload slots again" (10 s), then "the parked write completed at 60.8s, before the disk was free at 150s". This was in a full `slicefs --lib` run alone. 32 runs of the test alone (8 in parallel) passed. Commit `8f8019ad` adds the held writes and the clock waits to the failure text of that event wait.
