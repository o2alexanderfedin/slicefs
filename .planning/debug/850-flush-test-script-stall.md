---
status: awaiting_human_verify
trigger: "PR #850 CI Linux job (run 52101759555, job 161104146394): slicefs lib patient_wait_tests::e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back failed: ManualClock::advance panicked 'after 60s of real time, at 118.46s: loop the script of the test has not finished its pass'; 833 passed, 1 failed. Does the branch cause it?"
created: 2026-12-27T12:00:00Z
updated: 2026-12-27T13:40:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: awaiting_human_verify
---

## Current Focus

hypothesis: "CONFIRMED (see Evidence): the held count of the rig could count a write that had left the hold; a clock-driven thread then uploaded into the hold that only the script ends"
next_action: "CI of PR #850 on the pushed head; the fix is in the test rig only (patient_wait_tests.rs); #842 has a comment with the cause"
bug_class: Heisenbug (a race of the test rig under CPU load; one CI failure)

## Symptoms

expected: the flush test passes (the flush waits while uploads end, the disk is free at 150 s)
actual: at 118.46 s of the clock (round 2 of the script, ROUND x 2 = 118 s) the clock stopped; after 60 s of real time ManualClock::advance panicked: the script loop had not finished its pass
errors: "ManualClock::advance: after 60s of real time, at 118.46s: loop the script of the test (thread the script of the test) has not finished its pass"; before it 106 lines "the chunk store waited 150 ms for a free upload slot of a pack" (the retries of the flush), all within 0.8 s of real time, then 60 s of silence
reproduction: CI Linux job, full slicefs --lib run (one failure); not yet on this machine
started: the test and the rig are from Phase 70 (develop 254aba85); the branch adds no rig change (only tests at the end of the file)

## Eliminated

## Evidence

- timestamp: 2026-12-27T12:00:00Z
  checked: the CI log (gh run view 52101759555 --job 161104146394 --log)
  found: 106 retry lines of the flush between 11:35:19.78 and 11:35:20.60, then nothing until the panic at 11:36:20.6; clock at 118.46 s
  implication: the script began round 2 at 118 s, its slow_round loop saw the busy retry count move (0.46 s of clock), then its pass blocked in something with no 10 s event bound (an rt::until_with of end_held_uploads would panic "no event" at 10 s): fill_open_pack is left

- timestamp: 2026-12-27T12:05:00Z
  checked: git diff 254aba85 HEAD of patient_wait_tests.rs, storage-engine, chunk-store
  found: patient_wait_tests.rs: only new tests at the end (one hunk at 2892); storage-engine: no change; chunk-store: keep_lease_at_drop (the Drop of the front only)
  implication: the branch does not change the rig, the engine slot logic or the flush path of this test

- timestamp: 2026-12-27T12:10:00Z
  checked: storage-engine writer.rs store_at (the seal of a full open pack), tasks::enabled
  found: a put that fills the open pack and finds a free upload slot uploads the pack on its own thread when tasks::enabled() is false (SLICEFS_IO_MIB unset: the default, also in CI)
  implication: fill_open_pack on the script thread uploads into the slow backend when a slot is free; with the hold on and `event` mode, that write waits on a std condvar (rt::wait_while, 120 s) for a hold(false) that only the script calls: the script pass cannot end

- timestamp: 2026-12-27T12:15:00Z
  checked: SlowBackend::wait_in_hold (event mode) and end_held_uploads
  found: wait_in_hold: hold check, held += 1, rt::wait_while (locks, waits, unlocks), then held -= 1 with no lock. end_held_uploads: hold(false), until progress moved, hold(true), until held() >= 2, fill_open_pack.
  implication: a write released by hold(false) that returned from the wait but has not yet run `held -= 1` still counts. If the script then holds again and a new upload parks, held() reads 2 with one slot about to be free; the leaving write ends and frees its slot, and the next seal of fill_open_pack takes it

- timestamp: 2026-12-27T12:20:00Z
  checked: loops on this machine (branch 9bb51b8a): the test alone, 6 at once, 32 CPU burners, 15 rounds
  found: 90 runs, 0 failures
  implication: the race is rare; the module at 6 at once with 16 burners gives many #842-type failures (10 s event bounds: g839 8 of 24, the slow disk write of the rig), and one failure of this test of the #842 kind ("no event: the helpers fill both upload slots again", a pack write that runs its pass), not the CI stall

- timestamp: 2026-12-27T12:45:00Z
  checked: fault injection (experiment builds, not committed): a sleep of every second write that leaves the hold, before it takes itself off the held count (the gap of the old rig); RIG_RACE_MS=30; the flush test 6 at once, 2 rounds
  found: |
    branch, old rig: 12 of 12 runs fail: 13 stalls of 60 s ("ManualClock::advance: after 60s of real time ... loop the script of the test has not finished its pass" = the CI text, or the same with the drive closure of the flush), the other runs "the flush ended at 65s, before the disk was free at 150s"
    develop 254aba85 (own worktree, own CARGO_TARGET_DIR), old rig: 12 of 12 fail, the same two texts
    RIG_RACE_MS=5: 0 of 12 (the gap is too short to let a new upload park in it)
    stack sample (macOS sample) of a stalled develop run: the flush thread in ChunkStore::put -> Writer::store_at -> Core::upload -> SlowPacks::write_shared (patient_wait_tests.rs: the hold); the pump in ManualClock::advance -> settle
  implication: CONFIRMED: a clock-driven thread (the script in CI, the flush here) seals a pack into an upload slot that the rig takes as held, uploads it on its own thread (no hand-off: SLICEFS_IO_MIB unset) into the event-mode hold that only the script ends, and the clock stops. Pre-existing on develop; the branch does not cause it.

- timestamp: 2026-12-27T13:00:00Z
  checked: the fix (patient_wait_tests.rs SlowBackend::wait_in_hold): the hold check, the count up, the wait and the count down all under the hold lock (rt::wait_while takes and gives back the guard); the test hook after_hold (a pause after the write left the hold); the rig test the_slow_backend_does_not_count_a_write_that_left_the_hold
  found: |
    rig test: green; red under RIG850_count_off_after_the_lock (counted 1, want 0)
    fault injection on the fixed rig (the same sleep, now after the count went down): 0 of 18 runs fail
    loops, no injection, the flush test 6 at once with 32 CPU burners: branch before 0 of 90, develop 0 of 90, branch after 0 of 90 (the natural rate is too low to show on this machine)
    the patient_wait_tests module alone on the fixed rig: pass
  implication: the fix closes the gap; the 10 s event failures of the module under heavy load (#842: g839, "no event: the helpers fill both upload slots again" while a pack write of the rig runs on the disk) are another cause and stay in #842

- timestamp: 2026-12-27T13:35:00Z
  checked: gates on the fix (one cargo process at a time, each < 600 s); loops of the module under heavy load after the fix
  found: |
    slicefs lib alone 851 passed, 0 failed; slicefs integration 65, example 1, doc 2; cargo +1.100.0 clippy --workspace --all-targets -- -D warnings exit 0; storage-inventory, time-inventory --gate exit 0; fault-ledger --strict LEDGER ok
    module patient_wait_tests:: 6 at once with 16 burners, 4 rounds: branch before 14 of 24 runs with a failure, develop 6 of 24, branch after 7 of 24; all are 10 s event bounds of #842 ("no event: the helpers ended", "the commit waits for the gate", "the helpers fill both upload slots again") and one retry thread that waited 60 s for the clock after another test failed; none has the CI text before or after
  implication: the gates pass; the #842 failures under heavy artificial load are another cause (comment on #842)

## Resolution

root_cause: "test rig race (pre-existing, Phase 70, also on develop 254aba85): SlowBackend::wait_in_hold took a released write off the held count only after the wait returned, with no lock. end_held_uploads (hold(false), wait for an upload end, hold(true), wait for held() >= 2, fill_open_pack) could count a write that had already left the hold; that write then freed its upload slot, a put of a clock-driven thread (the script in CI) sealed a pack into the free slot and uploaded it on its own thread into the event-mode hold that only the script ends; the clock stopped at 118.46 s and ManualClock::advance failed after 60 s of real time."
fix: "the held count changes only under the hold lock: check, count up, wait, count down, then let the lock go (rt::wait_while takes and gives back the guard); hold() already takes the lock. So after hold(true) returns, held() counts only writes that stay in the hold until the next hold(false), and held() >= 2 means both upload slots are held. Test hook after_hold for the rig test. No timeout or retry changed."
oracle_type: specified (held count 0 after the next hold; the flush test passes with no stall)
verification: "rig test red/green (RIG850 mutation); injection 30 ms: old rig 12/12 fail (branch) and 12/12 (develop), fixed rig 0/18; loops 90/90 pass before and after; gates in the PR commit"
files_changed: [crates/slicefs/src/patient_wait_tests.rs]
