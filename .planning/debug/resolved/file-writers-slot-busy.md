---
status: resolved
trigger: "chunk-store::file_writers_memory file_writers_with_16mib_chunks_stay_below_512mib FAIL 56 s (Linux Docker coverage run, seen once 2026-12-20): Io(TimedOut, StoreWaitTimeout(\"the chunk store waited 10 s for a free upload slot of a pack\")) at file_writers_memory.rs:36:47"
created: 2026-12-19T00:00:00Z
updated: 2026-12-20T00:20:00Z
---

## Current Focus

hypothesis: CONFIRMED (H1).
reasoning_checkpoint:
  hypothesis: "With background_uploads on, puts of many threads on one writer fill the large slots; writer.rs store_in exempted only a busy pack of the same thread from slot_wait, so a put of another thread waited 10 s of real time and gave Busy (StoreWaitTimeout) when one upload was slower than 10 s."
  confirming_evidence:
    - "seal.rs a_put_does_not_get_busy_from_the_background_uploads_of_other_threads: Busy(100ms) in 30 of 30 runs before the fix"
    - "pre-fix file_writers_memory in Docker with writes throttled to 512 KB/s: the exact panic at file_writers_memory.rs:36:47 with StoreWaitTimeout"
  falsification_test: "the post-fix binary under the same throttle and bound still panics with StoreWaitTimeout (it did not: no panic in 150 s)"
  fix_rationale: "the slots hold uploads that the writer's own upload threads run; each ends with Ok or an error, so the wait needs no time limit for any thread (as 508dd74c gave one thread); the slot count (RAM bound) is not changed"
  blind_spots: "the instrumented coverage run itself was not repeated (the owner runs it); the mount path with large chunks now waits in the engine (holding the write attempt's locks) in place of the #170 Busy retry, as one thread already did since 508dd74c"
  candidate_causes:
    - "code: own-thread-only exemption in store_in (confirmed)"
    - "config: Tuning::slot_wait 10 s and large_slots 2 for 16 MiB chunks (amplifies, not the cause: a longer limit only moves the failure)"
    - "environment: coverage + nextest 2*nproc load / slow disk makes one upload > 10 s (trigger, not the cause)"
  and_gate: "yes: code rule AND an upload slower than slot_wait; the fix removes the code condition, so no environment can trigger it"
next_action: owner runs scripts/safety/coverage.sh; on confirm, archive to resolved/ and add the knowledge-base entry
bug_class: Bohrbug in logic, trigger depends on upload speed

## Symptoms

expected: 8 FileWriter threads write 64 MiB each with 16 MiB chunks; all writes succeed, however slow the uploads are.
actual: fw.write gives Io(TimedOut, StoreWaitTimeout("the chunk store waited 10 s for a free upload slot of a pack")) after 56 s of test time.
errors: called `Result::unwrap()` on an `Err` value: Io(Custom { kind: TimedOut, error: StoreWaitTimeout("the chunk store waited 10 s for a free upload slot of a pack") }) at crates/chunk-store/tests/file_writers_memory.rs:36:47
reproduction: scripts/safety/coverage.sh (instrumented build, nextest --test-threads 2*nproc); seen once.
started: after plan 57-07 (background_uploads default on, 2026-12-18/19).

## Eliminated

## Evidence

- timestamp: 2026-12-19T00:00:00Z
  checked: chunk-store/src/engine.rs:229 map_err; storage-engine/src/writer.rs store_in (1786-1840)
  found: StoreWaitTimeout("a free upload slot of a pack") is the front mapping of storage_engine::Error::Busy(slot_wait). Busy is returned only in store_in when the slots are full, the put is not `own` (no busy large pack with owner == this thread) and slot_backpressure is off, after `slot_wait` on the store clock (real clock in ChunkStore::open).
  implication: the 10 s is Tuning::slot_wait (default 10 s, store.rs:423), a real-time limit in product code.

- timestamp: 2026-12-19T00:00:00Z
  checked: writer.rs struct Writer / Core / Flight; ChunkStore front
  found: slots are per writer (Flight in Core), and one ChunkStore front has one writer, shared by all threads that put. large_slots() = max(2, 32 MiB / 16 MiB) = 2.
  implication: 8 FileWriter threads share 2 large slots.

- timestamp: 2026-12-19T00:00:00Z
  checked: chunk-store/src/file.rs cut() and WINDOW; 57-07-SUMMARY line 162
  found: WINDOW is held across store.put of each big chunk. Before 57-07 (upload on the put thread) the holder uploaded inline, so at most 1 large upload of FileWriters ran and the 2 slots were never full: other threads waited on the WINDOW mutex (no limit). With background uploads the put returns at the seal, WINDOW goes to the next thread, 2 uploads of other threads fill the slots, and the next put waits with the slot_wait limit.
  implication: 57-07 turned a no-limit wait (WINDOW) into a 10 s limited wait (slot) for multi-thread writers. Regression of 57-07.

- timestamp: 2026-12-19T00:00:00Z
  checked: git log -S slot_wait (2621b76c 41-28, bc4447a5 49-14, 508dd74c 57-07); slicefs-cli/tests/store_busy_tests.rs header; slicefs/src/filesystem.rs note_store_busy
  found: slot_wait/Busy (41-28, #170) is a signal for the mount: a write request retries with the commit gate released until store_busy_limit. It is not crash or lease safety (nothing is lost, lease not failed). bc4447a5 had the same cause for seed ("8 workers share 2 upload slots; a put gave Busy after slot_wait") and cured it with opt-in wait_for_slots. 508dd74c cured only the one-thread case of background uploads.
  implication: the 10 s limit on a wait for background uploads is an accidental real-time timeout, not a design rule.

- timestamp: 2026-12-19T00:00:00Z
  checked: scripts/docker-linux-test/coverage.sh
  found: nextest runs --test-threads 2*nproc instrumented tests at once.
  implication: CPU and disk oversubscription can make one 16 MiB pack upload (hash of the pack + write + fsync) take > 10 s.

- timestamp: 2026-12-19T23:45:00Z
  checked: new test seal.rs a_put_does_not_get_busy_from_the_background_uploads_of_other_threads at HEAD (before the fix)
  found: panicked "a wait for background uploads gives no Busy: Busy(100ms)"; 30 of 30 runs fail.
  implication: H1 confirmed deterministically: a put whose large slots hold background uploads of other threads gives Busy after slot_wait.

- timestamp: 2026-12-19T23:44:00Z
  checked: pre-fix file_writers_memory binary in Docker slicefs-fusetest, --device-write-bps /dev/vdb:2mb, bound 240 s
  found: no failure in 240 s (killed by timeout, exit 124): two uploads of ~4 MiB end in < 10 s at 2 MB/s.
  implication: the failure needs one upload slower than 10 s.

- timestamp: 2026-12-19T23:49:00Z
  checked: same pre-fix binary, --device-write-bps /dev/vdb:512kb, bound 150 s
  found: thread panicked at crates/chunk-store/tests/file_writers_memory.rs:36:47: Io(Custom { kind: TimedOut, error: StoreWaitTimeout("the chunk store waited 10 s for a free upload slot of a pack") }) - the exact error of the coverage run.
  implication: the product failure reproduces when uploads are slow (slow disk); the uploads are slow, not stalled.

- timestamp: 2026-12-19T23:58:00Z
  checked: post-fix file_writers_memory binary, same Docker throttle (--device-write-bps /dev/vdb:512kb), same 150 s bound
  found: no panic and no StoreWaitTimeout line in 150 s (still running at the bound, exit 124). Pre-fix panicked inside the same bound.
  implication: the fix removes the product failure under slow uploads; the slot bound still holds (the test is slow because the disk is throttled).

- timestamp: 2026-12-19T23:55:00Z
  checked: seal.rs after the fix (cargo test -p storage-engine --test seal)
  found: 29 passed; the new test passed 50 of 50 runs; a_large_put_gives_busy_after_slot_wait (background off, T-57-06) still passes.
  implication: the rule changed only for large packs with background uploads on.

- timestamp: 2026-12-20T00:02:00Z
  checked: can a no-limit wait hang? Writer::close(mut self) (writer.rs:2906) stops the upload threads; ChunkStore::close takes slot.write(), and each put holds slot.read() (engine.rs with_writer).
  found: no put runs while the upload threads stop, so a queued background pack always has a thread; an upload ends with Ok or an error (error: the pack is not busy, the waiter claims it and uploads it itself, wait_slot).
  implication: the wait is bounded by the end of an upload (backend request limits), as an inline upload of the put thread is; no new hang path.

- timestamp: 2026-12-20T00:25:00Z
  checked: why the 57-07 Linux check did not catch it (57-07-SUMMARY line 93; chunk-store/tests/front_bounded_memory.rs:145-155)
  found: the 57-07 Linux run measured front_16mib_chunks_8_writers_stay_below_512mib (382 MiB). That test calls wait_for_upload_slots() and sets slot_wait = 0 (#541: the real time of a slow disk failed it once), so it never uses the timed wait. file_writers_with_16mib_chunks_stay_below_512mib has no such opt-out and was not in that run.
  implication: why not caught: the multi-thread memory test that ran opts out of slot_wait; no test had many putting threads with background uploads and a slow upload.

- timestamp: 2026-12-20T00:26:00Z
  checked: cargo test -q -p slicefs-cli --test store_busy_tests (rig: default profile, small chunks, 4 KiB puts: ordinary packs only)
  found: 7 passed, exit 0.
  implication: the #170 Busy contract of the front for packs of many objects is unchanged.

## Resolution

root_cause: crates/storage-engine/src/writer.rs store_in (the slot wait at HEAD lines 1814-1832): with Tuning::background_uploads on, a large put returns at the seal, so many putting threads of one writer (8 FileWriter threads of one ChunkStore; WINDOW no longer serializes the uploads) fill the 2 large slots. The no-limit rule of 508dd74c covered only a busy pack of the same thread (Sealed.owner == current thread); a put whose slots hold uploads of other threads waited at most Tuning::slot_wait (10 s, real clock in a ChunkStore) and gave Error::Busy -> StoreWaitTimeout. A slow but correct run (coverage + nextest 2*nproc load, or a slow disk) failed a user write.
fix: with background_uploads on, a large put that finds the large slots full waits until an upload ends with no slot_wait limit, for the packs of any thread (the slots hold uploads of the writer's own upload threads; each ends, well or with an error, and a failed pack is uploaded again by the waiter). The slot bound (RAM) stays. Sealed.owner removed (no reader). slot_wait/Busy unchanged for packs of many objects and for background_uploads off (#170 mount retry design).
verification: RED test fails 30/30 before, passes 50/50 after; cargo test -q -p chunk-store -p storage-engine 681 passed 0 failed 5 ignored (exit 0); clippy -p storage-engine --all-targets clean; Docker throttled 512 KB/s pre-fix panics with StoreWaitTimeout, post-fix no panic in the same 150 s; Docker unthrottled post-fix file_writers_memory passed, peak_rss_mib=268 grew_mib=263 (limit 512). No separate mutation run after the fix: the RED evidence is the pre-fix code (own-thread rule), which fails the new test 30/30. Post-fix throttled run: no Busy in 150 s, not run to the end. slicefs-cli store_busy_tests (the one consumer of front Busy): 7 passed. The coverage run was not repeated (owner runs it). oracle_type: specified (no Busy, Ok result, no clock slice). guardrail: the formal fix-acceptance checklist was not run; the signals above are the ones that ran.
files_changed: [crates/storage-engine/src/writer.rs, crates/storage-engine/src/store.rs, crates/storage-engine/tests/seal.rs, docs/design/chunk-store.md]

## Resolution (2026-12-20)

Confirmed fixed: the coverage gate passed on the fixed code: 3,113 of 3,113 tests, workspace 95.53 against the 95.00 floor. Follow-up for packs of many objects: #734.
