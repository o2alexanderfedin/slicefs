---
phase: 57-branch-open-at-scale
plan: 07
subsystem: storage-engine
tags: [background-uploads, upload-slots, ab-bench, first-commit, large-chunks, bopen-05]

requires:
  - "57-01: owner answer D14 = yes (background upload, if measured)"
  - "57-02: Tuning::large_seals_in_flight, the A/B generator, the D14 facts"
provides:
  - "Tuning::background_uploads (default on): a large put returns when its one-entry pack is sealed; at most large_seals_in_flight writer threads upload such packs"
  - "the final interleaved A/B (runs/upload-final) with slots 2/4/8 and the switch on/off"
  - "docs/design/chunk-store.md section 'Uploads of large chunks (#709)'"
affects: [57-11]

actuals:
  tokens: 57657
  tasks: 3
  commits: 5

plan_head_before: c6456cf1fd8f358e32ba645524cfd4eac70c2d7c
plan_head_after: 508dd74c433907a1e1f980dfcafecb4aeb42300c

tech-stack:
  added: []
  patterns: ["a shared Core (flight, state, condvars) in an Arc, so writer-owned threads upload with no Writer", "an injectable switch in Tuning (no global pool); threads owned by the writer, joined on close and drop"]

key-files:
  created:
    - .planning/phases/57-branch-open-at-scale/runs/upload-final/
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/tests/seal.rs
    - crates/storage-engine/tests/big_objects.rs
    - crates/chunk-store/examples/first_commit_ab.rs
    - scripts/upload-slots/ab.sh
    - scripts/upload-slots/table.py
    - docs/design/chunk-store.md

key-decisions:
  - "Case B of the plan rule: gap left at jobs 1, max_in_flight 1, time in the PUTs, D14 yes"
  - "Tuning::background_uploads default on: at +40 ms, jobs 1, 2 slots, on 13308 [13247-13435] ms against off 29608 [29459-29822] ms"
  - "An error of an upload thread: each put gives a copy until the next flush; that flush gives it once and clears it; the failed pack stays sealed and the flush after it uploads it again"
  - "large_seals_in_flight stays 2: a higher default is an owner decision (RAM)"
  - "A put whose own background packs fill the large slots waits with no slot_wait limit (as it waited for its own inline upload before), so one putting thread never gets Busy"

requirements-completed: []

duration: 90min
completed: 2026-12-19
status: complete
---

# Phase 57 Plan 07: Background uploads of large packs Summary

A large put now returns when its one-entry pack is sealed, and up to `large_seals_in_flight` threads of the writer upload those packs (`Tuning::background_uploads`, default on). The first commit of 256/1024/4096 at +40 ms went from 29608 ms to 13308 ms with one putting thread, but the gap to 4/8/32 is still there at the default values.

**BOPEN-05 not met.** At the default values (switch on, `large_seals_in_flight` 2) the final ratio at +40 ms is **1.88 at jobs 1** and **4.30 at jobs 4** (threshold: below 1.5 at both). With the switch on and 8 slots the ratio is 0.70 (jobs 1) and 1.40 (jobs 4), below 1.5 at both; with 4 slots it is 1.03 and 2.38. The default of `large_seals_in_flight` was not changed (owner decision, see the end).

S = c6456cf1fd8f358e32ba645524cfd4eac70c2d7c (HEAD at the start of the plan).

## Case

Rule (plan Task 1): ratio = median first-commit time of 256/1024/4096 over 4/8/32 at +40 ms; a gap is a ratio of 1.5 or more.

| Check | Fact (57-02 `## D14 input`) | Result |
|---|---|---|
| Before run has a gap? | 5.39 (jobs 1), 12.61 (jobs 4) | yes: not case N |
| Gap left after the slots of 57-02? | jobs 1: 6.00 / 5.99 / 5.98 (slots 2/4/8); jobs 4: 13.65 / 13.81 / 14.11 | yes: not case A |
| `max_in_flight` at jobs 1 | 1 at each slot value | not case D |
| Time spent outside the PUTs? | no: 57-02 says the jobs-1 gap is waits for uploads (27.1 s for 573 PUTs) | not case D |
| D14 (57-01 `## Owner answer`) | "Yes, if measured" | B, not C |

**Case B.**

## What was built

- `Tuning::background_uploads` (`store.rs`): doc with the RAM bound (`large_seals_in_flight x (max_object + 102)`, unchanged) and the A/B numbers of its default. The doc of `large_seals_in_flight` now says when more slots help.
- `writer.rs`: `flight`, `state` and the `slot` condvar move into `Core` (an `Arc`), with `upload`, `write_pack` and `take_num`; a new `work` condvar for idle threads. `Uploads` owns the threads (named `slicefs-upload`, at most `large_seals_in_flight`, started when a queued pack finds no idle thread) and joins them on `close` (first step) and on drop. A sealed large pack keeps `busy: true` while it waits in `Flight::queue`, so `flush` and `wait_slot` do not take it as a failed pack. The upload order (index first, then out of the sealed list) is the one of today, so a get finds the object in RAM or in the index.
- Errors: an upload thread keeps its first error in `Flight::failed`, under the same lock that marks the pack failed. Each put gives a copy (`again`, because `Error` is not `Clone`). `flush` waits until no upload of its packs runs, then gives the error once and clears it; it does not retry the failed pack in that call; the next flush does. A commit calls `flush` in `prepare`, so it fails and names no pack.
- Own-pack wait (fix 508dd74c, found in review after the default flip): with the switch on, one putting thread can fill the large slots, which it never could before (it uploaded inline). Only `seed` sets `wait_for_upload_slots`; `import`, rehash, tar and the mount writers would have got `Busy` after `slot_wait` (10 s) when two uploads take that long (a slow link with big chunks). Now a put whose own pack (`Sealed.owner`, the putting thread) is in flight waits with no limit, as it waited for its own upload before; a wait for packs of other threads keeps the `slot_wait` limit. The bench sets `wait_for_upload_slots`, so the fix does not change the path that the final A/B measured.
- `Writer::upload_threads()`: a reader of the live thread count that works after close (for the tests).
- Ordinary and small packs keep their upload on the thread of the put.

## Tests

- `seal.rs`, `fn ` count 65 before, 73 after (+8). New: `one_putting_thread_does_not_get_busy_from_its_own_uploads` (fails with `Busy` when the own-pack rule is turned off: checked by a mutation run), `a_large_put_returns_before_its_upload_ends`, `a_failed_background_upload_is_given_by_put_and_flush`, `background_uploads_keep_the_large_slot_bound` (2 slots, 5 puts from one thread, 2 in the gate, the third put waits on the store clock, 2 threads), `close_and_drop_end_the_upload_threads` (0 threads after close and after drop), `a_lost_lease_gives_lease_lost_with_background_uploads`. `LargeGate` can fail one large write with `NoSpace` (not unclear: no retry on the store clock). No new real-time wait: `grep -v '^ *//' seal.rs | grep -c thread::sleep` prints 1 (the existing `until`).
- The tests of 57-02 (`class_tuning`) now set `background_uploads: false`, so they still test the path of the put thread.
- `big_objects.rs`: the gate tests (16 MiB, 4 MiB, the long 1 GiB) follow the default (on); `..._of_4mib_chunks_background` (on) and `..._of_4mib_chunks_upload_on_put` (off) pin the switch; the default is asserted on. Linux runs in the `slicefs-fusetest` image with no host build at the same time (`docker run ... cargo test -p storage-engine --test big_objects -- --nocapture --test-threads 1 big_objects_memory_256mib`), at 508dd74c: 16 MiB on `grew_mib=81` (57-02, off: 64), 4 MiB on 20, 4 MiB on (pinned) 20, 4 MiB off 16; 4 passed (bounds about 288 MiB and 136 MiB). `cargo test -p chunk-store --test front_bounded_memory -- --nocapture front_16mib_chunks_8_writers` (default on): `BIGCHUNK peak_rss_mib=382 grew_mib=378` (57-02: 380/375), limit 512, passed.
- `cargo test -q -p storage-engine -p chunk-store` with the default on: 612 passed, 0 failed (at d42bd530); 614 passed, 0 failed at 508dd74c (with the 2 new tests). `cargo test -q -p slicefs-cli` ran at d42bd530, before the own-pack fix (the fix only removes a `Busy` path). `cargo check --workspace --all-targets`: clean (only the old warnings of vendored fuser).
- `cargo test -q -p slicefs-cli` on macOS with the default on: 1256 passed, 0 failed (exit 0). The Linux-only FUSE tests of the CLI were not run in Docker in this plan.

## Behavior change of the default

With the switch on (default), the error of a failed background upload is given by each later put of the writer (`put_node` too) until the next flush; before, only the put whose inline upload failed gave it, and later puts worked. Every flow reaches a flush: `import`, `seed` and tar end with a sync or a commit (they stop on a put error, as they did before on an inline upload error); a mount runs `sync` on the commit timer (`commit_timer.rs:104`), on a commit and on close. So the window of failed puts ends at the next sync or commit. Upload errors of large packs now show at a later put or at the flush, not at the put of that chunk.

## Final A/B

Command (binary: release build of a89c6274, copied to the scratchpad before the run; no cargo command ran during it):

```text
BIN=<first_commit_ab of a89c6274> AB_ROUNDS=3 AB_LARGE_SLOTS="2 4 8" AB_BACKGROUND="on off" timeout 5400 scripts/upload-slots/ab.sh run .planning/phases/57-branch-open-at-scale/runs/upload-final
```

144 runs, mem backend, 1 GiB, dirty tree false, load1 24.6 to 151.3. Ratios at +40 ms:

| jobs | slots | switch off | switch on |
|---|---|---|---|
| 1 | 2 (default) | 4.42 | **1.88** |
| 1 | 4 | 4.39 | 1.03 |
| 1 | 8 | 4.47 | 0.70 |
| 4 | 2 (default) | 9.28 | **4.30** |
| 4 | 4 | 9.66 | 2.38 |
| 4 | 8 | 9.46 | 1.40 |

Default rule (plan Task 3): at +40 ms, jobs 1, slots 2: on 13308 [13247-13435] ms, off 29608 [29459-29822] ms. On is below off and outside its range: **default on**.

## Deviations from Plan

**1. [Rule 3 - Blocking] `ab.sh` and `table.py` changed.** Not in `files_modified`. The switch had to be a variant in the file name and in the grouping, or the on and off runs would overwrite each other. Old run folders read as `default` in the new column (checked on `runs/upload-slots`). Commit a89c6274.

**2. [Additive] Slots 2, 4 and 8 in the final run.** The plan asks for the switch values only. The slot values give the owner the facts for the slot default (see below). The plan rule for the default and for BOPEN-05 uses the default slot value 2.

**3. [Reading] Lost lease.** Today a put on the calling thread does not check the lease; `renew` and the commit give `LeaseLost`. The upload threads do the same: they do not stop when the lease is lost; the test shows `LeaseLost` at `renew` and at the commit, and no commit of the old writer.

**4. [TDD order] Task 2 tests came after the code of Task 1.** The tracer task built the error, close and slot paths, so the Task 2 tests passed at their first run (no RED). The RED of the Task 1 test is the design: with the put on the calling thread, `put` parks in the gate on the test thread and the watchdog aborts.

**5. [Tooling] Linux memory test with `docker run` of the `slicefs-fusetest` image.** `run.sh` has no mode for one storage-engine test; it is not a FUSE test. Same image and volumes as `run.sh`. It ran when no host build ran.

**6. [Rule 1 - Bug] `Busy` for one putting thread (fix 508dd74c).** See "What was built". Found in review after the default flip; test added.

**7. [Doc] `store-index.md` and `LONG-TESTS.md`.** One sentence in the D14 reason of `store-index.md` links to the new section; `LONG-TESTS.md` names the switch of the memory tests.

**8. [Doc] Slots table.** The doc copies the before tables (both), the ratio table of the slots run and the final tables (both), with no number changed. The 24-row main table of the slots run is not copied.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/chunk-store.md | edit | yes | ok |
| docs/design/store-index.md | edit (new in plan 57-01) | yes | ok |
| docs/user/README.md | edit (plan 57-03) | yes | ok |
| docs/user/limits.md | edit (plan 57-03) | yes | ok |

The section of `chunk-store.md` was drafted in STE, then a review pass changed 4 phrases (an `-ing` heading, a noun chain, "streaming", FUSE spelled out); `same-facts` of draft and final: ok; `pages docs/design/chunk-store.md`: ok. `store-index.md` got one sentence with a link (written plain; `pages`: ok). The rows of `docs/user/*` are those of plan 57-03; those pages are not changed here.

## Known Stubs

None.

## Threat Flags

None new. T-57-19: flush waits for each sealed pack and gives the error; the failed-upload test shows that the commit fails and names no pack. T-57-20: at most `large_seals_in_flight` threads, joined on close and drop (test), RAM bound unchanged (Linux test). T-57-21: tables copied with a row check; the doc says the gap is not closed at the default values.

## Owner decision needed

- **Default of `large_seals_in_flight`.** With the switch on, 8 slots meet the BOPEN-05 threshold at both job counts (0.70 and 1.40; the jobs-4 margin is thin: medians 2868 [2805-3246] ms for 4/8/32 and 4014 [3936-4123] ms for 256/1024/4096, so the ratio of the ranges spans about 1.21 to 1.47), 4 slots meet it at jobs 1 only (1.03; 2.38 at jobs 4), 2 slots at neither. RAM per writer for the large packs is `slots x (max_object + 102)`: 8 slots are about 32 MiB with 4 MiB chunks and about 128 MiB with 16 MiB chunks (no 16 MiB run was made). Options: keep 2 (BOPEN-05 stays not met), raise to 8 (or 4), or make it follow the chunk size.
- The `WINDOW` lock of `FileWriter::cut` is not changed; with the switch on, it is free before the upload, but a put that waits for a free slot still holds it.

## Self-Check: PASSED

- Commits found as ancestors of HEAD: 2c40f296, 6329ab9c, a89c6274, d42bd530, 508dd74c (`git rev-list --count c6456cf1..HEAD` = 5; the docs commit of this SUMMARY comes after).
- Files: `runs/upload-final/table.md` present; `grep -c '^## Uploads of large chunks (#709)' docs/design/chunk-store.md` = 1; `grep -c scripts/upload-slots/ab.sh` = 2; every row of the final table is on the page (74 rows); before 14/14 and slots-ratio 13/13 rows too.
- `docs-check pages` (chunk-store.md, store-index.md), `same-facts` and `summary` against origin/develop: ok.
- `grep -c background_uploads crates/storage-engine/src/store.rs` >= 1; `grep -c 'fn a_large_put_returns_before_its_upload_ends' seal.rs` = 1.
- Not done on purpose: `requirements mark-complete` (BOPEN-05 is not met).
