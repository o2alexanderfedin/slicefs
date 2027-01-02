---
status: awaiting_human_verify
trigger: "PR #850 head fe2d408c, safety.yml coverage job (run 52108708672, llvm-cov): chunk-store upload_slots::eight_file_writers_with_big_chunks_store_all_while_uploads_end_every_59_s: writer 4 gave StoreWaitTimeout(\"no pack upload of the store ended for 60 s (the upload slots stay full)\") after 1357s (upload_slots.rs:686). Suspected #843 (upload threads hold no clock track between the queue and the pack write)."
created: 2026-12-27T14:00:00Z
updated: 2026-12-27T15:00:00Z
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: awaiting_human_verify
---

## Current Focus

hypothesis: "CONFIRMED (see Evidence): not the window of #843 (queue -> pack write) but the window after it: the rig step 'one held upload ends' returned when the write ended in the backend (Turnstile `ended`), while the engine counts the end of the upload (`Store::progress`) later on the upload thread, off the clock (index and delta work after write_shared). The test then moved the clock; when the count came after the next round as well, a writer that waits for a large slot saw no upload end for 118 s and gave the stall error"
next_action: "owner review of fix/843-upload-clock-track (pushed, no PR by instruction)"
bug_class: Heisenbug (a race of a test rig with the upload thread; slow under coverage)

## Symptoms

expected: the 8 file writers store their files while one held upload ends at each 59 s step
actual: under llvm-cov, writer 4 gave the busy error of the slot stall after 1357 s of the test clock
errors: StoreWaitTimeout("no pack upload of the store ended for 60 s (the upload slots stay full)") at upload_slots.rs:686
reproduction: one CI coverage run; two earlier coverage runs of the branch passed
started: the test is from Phase 70 (develop 254aba85)

## Eliminated

- hypothesis: "#843: an upload thread holds no clock track between the queue and the pack write, so the clock moves before the write starts"
  evidence: "a delay of 50 ms on the upload thread before write_pack (experiment build, develop): 0 of 12 runs fail. The script of the test waits in real time for a held write before it ends a round, so the clock does not move in that window here"
  timestamp: 2026-12-27T14:20:00Z

- hypothesis: "the chunk-store change of PR #850 (04cf9b06: ChunkStore::keep_lease_at_drop) plays a part"
  evidence: "the change only adds a flag that the Drop of a front reads (default off); the test drops its fronts only at its end; the failure is the same on develop 254aba85 under the injection below"
  timestamp: 2026-12-27T14:20:00Z

## Evidence

- timestamp: 2026-12-27T14:05:00Z
  checked: the test and its rig (crates/chunk-store/tests/upload_slots.rs); Core::upload and write_pack (storage-engine writer.rs); Stall::observe (stall.rs)
  found: |
    The script of the test, at each 59 s round: wait (real time) for a held write, then Turnstile::release_one, which returns when the write ended in the backend (`ended`). Then the main thread moves the clock 59 s when a writer waits on the clock.
    Core::upload on an upload thread: write_pack -> write_shared (the Turnstile), then st.add (index), fresh, the delta entries, then the flight lock, `Store::progress += 1`, notify. That tail runs after the backend returned, with no clock track.
    Stall::observe: the stall time starts again only when the waiter sees a new count.
  implication: if the count of round k comes after the clock moved past the deadline of a waiter (its last seen count + 60 s), the waiter gives the stall error

- timestamp: 2026-12-27T14:25:00Z
  checked: fault injection (experiment builds, not committed, own target dir): a sleep on the upload thread after write_pack and before the count (EXP_UPLOAD_POST_MS), develop 254aba85 rig; 6 runs at once, 2 rounds
  found: "1 ms: 5 of 12 fail; 5 ms: 12 of 12; 50 ms: 12 of 12; each failure is the CI text: `writer N gave Io(Custom { kind: TimedOut, error: StoreWaitTimeout(\"no pack upload of the store ended for 60 s (the upload slots stay full)\") }) after ...s` at upload_slots.rs:686. With the sleep before write_pack (EXP_UPLOAD_PRE_MS=50): 0 of 12"
  implication: CONFIRMED: the gap between the end in the backend and the count of the engine; a slow tail (coverage instrumentation) is enough

- timestamp: 2026-12-27T14:30:00Z
  checked: loops with no injection, develop, the test 6 at once with 32 CPU burners, 20 rounds
  found: "0 of 120"
  implication: the natural rate on this machine is too low to show; the coverage build makes the tail slower

- timestamp: 2026-12-27T14:50:00Z
  checked: the fix and its tests
  found: |
    end_one_upload (rig step): release_one, then wait (event poll, EVENT bound) until Store::progress moved; the script of the test uses it.
    Turnstile::return_late(clock, by): a held write that ended returns to the engine only after the clock moved by `by` or after LATE_BOUND (200 ms) of real time: it widens the gap without an engine hook.
    New tests: ending_one_held_upload_waits_until_the_engine_counted_it (rig unit), eight_file_writers_store_all_also_when_the_backend_returns_late (the test body with late returns, two rounds).
    Mutation STEP_ends_at_the_backend_end (the step returns at the end in the backend, the old rule): both new tests red: "the step returned before the engine counted the end of the upload (0 -> 0)" and "writer 3 gave ... StoreWaitTimeout(\"no pack upload of the store ended for 60 s ...\") after 1298s" (the CI text). The old test stays green (its gap is short here).
    Injection on the fixed rig (EXP_UPLOAD_POST_MS=1, 5, 50): 0 of 36.
    Other release sites of the engine and chunk-store rigs (sc2, eng01, eng02) do not move the clock after the release: not affected. patient_wait_tests (end_held_uploads) and seal.rs already wait for Store::progress.
  implication: the rig step now ends at the end of the upload as the engine counts it

- timestamp: 2026-12-27T15:20:00Z
  checked: loops after the fix (no injection), gates, issues
  found: |
    the two eight-writer tests, 6 at once with 32 CPU burners, 20 rounds: 0 of 120 runs fail
    gates (own CARGO_TARGET_DIR, one cargo process at a time, each < 600 s): cargo test -p chunk-store 220 passed, 0 failed, 3 ignored; cargo +1.100.0 clippy --workspace --all-targets -- -D warnings exit 0; storage-inventory and time-inventory --gate exit 0; fault-ledger --strict LEDGER ok
    issue #851 opened (the cause, not the window of #843); comment on #843 (its window gave 0 of 12; still open)
  implication: done on the branch fix/843-upload-clock-track; PR #850 keeps the old rig until develop has the fix

## Resolution

root_cause: "test rig (pre-existing, Phase 70): the step 'one held upload ends' of upload_slots.rs ended at the end of the write in the backend; the engine counts the upload end later on the upload thread (after write_shared returns: index, delta, flight lock), off the clock. The test moved the clock in that gap; when the count was later than the next round too (slow under llvm-cov), a writer waiting for a large slot saw no count change for 118 s > the 60 s stall and gave StoreWaitTimeout."
fix: "end_one_upload: the step waits until Store::progress moved; the script uses it. Turnstile::return_late for the red tests. No engine change, no timeout or retry changed."
oracle_type: specified (Store::progress moved when the step returns; every writer stores its file with no busy error)
verification: "see Evidence and the gates in the commit"
files_changed: [crates/chunk-store/tests/upload_slots.rs]
