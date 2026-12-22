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
  - "Owner answer 2026-12-19 (addendum): large slots = max(2, 32 MiB / max_object) from Tuning::large_seal_bytes_in_flight; large_seals_in_flight is an Option override that wins; BOPEN-05 met (0.59 / 1.07)"
  - "A put whose own background packs fill the large slots waits with no slot_wait limit (as it waited for its own inline upload before), so one putting thread never gets Busy"

requirements-completed: [BOPEN-05]

duration: 90min
completed: 2026-12-19
status: complete
---

# Phase 57 Plan 07: Background uploads of large packs Summary

A large put now returns when its one-entry pack is sealed, and up to `large_seals_in_flight` threads of the writer upload those packs (`Tuning::background_uploads`, default on). The first commit of 256/1024/4096 at +40 ms went from 29608 ms to 13308 ms with one putting thread, but the gap to 4/8/32 is still there at the default values.

> Superseded by the addendum "Owner answer (2026-12-19): upload slots from a byte budget" at the end: with slots from a 32 MiB budget (8 for 4 MiB chunks), BOPEN-05 is met.

**BOPEN-05 not met (at the values of this plan).** At the default values (switch on, `large_seals_in_flight` 2) the final ratio at +40 ms is **1.88 at jobs 1** and **4.30 at jobs 4** (threshold: below 1.5 at both). With the switch on and 8 slots the ratio is 0.70 (jobs 1) and 1.40 (jobs 4), below 1.5 at both; with 4 slots it is 1.03 and 2.38. The default of `large_seals_in_flight` was not changed (owner decision, see the end).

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

## Owner answer (2026-12-19): upload slots from a byte budget

The owner decision on the default of `large_seals_in_flight` (see "Owner decision needed" above): the number of large slots comes from a byte budget of 32 MiB for each writer, `slots = max(2, 32 MiB / max_object)`. No new PLAN file; this addendum records the change.

**BOPEN-05 is met.** At +40 ms with the default values, the ratio is **0.59 [0.52-0.72] at jobs 1** and **1.07 [1.06-1.38] at jobs 4**. Both medians are below 1.5, and both min-max ranges are entirely below 1.5. BOPEN-05 is marked complete in REQUIREMENTS.md.

S = ed025369f891ec05778a93bdea24cce56fddac6b (HEAD at the start of this change).

### What was built (commit 9b8f7f3b)

- `Tuning::large_seal_bytes_in_flight: usize` (default `32 << 20`): the budget. Injectable as any other `Tuning` field; no global.
- `Tuning::large_seals_in_flight` is now `Option<usize>`. `None` (default): the slots come from the budget. `Some(n)`: an override that wins over the budget, also when `n` is 2 (the old default). `Some(0)` is still refused at the open of a writer (`BadInput`). An `Option` was used because a `== default` test (as `ChunkStore::prepare` does for other sizes) cannot tell an explicit 2 from the default.
- `Tuning::large_slots()`: the one place that resolves the count, `large_seals_in_flight.unwrap_or(max(2, budget / max_object))`. The writer uses it at its three sites (thread start, tuning check, slot check). `ChunkStore::prepare` needed no change: it sets `max_object` from the profile (at least 1 MiB), and the count follows lazily.
- The divisor is `max_object`, not the raw profile max: a slot buffer is bounded by `max_object`, and `max_object` is at least 1 MiB.

| Profile max chunk | `max_object` | slots |
|---|---|---|
| 32 KiB (default profile 4/8/32) | 1 MiB | 32, not used: no chunk reaches `large_object_min` (1 MiB) |
| 1 MiB | 1 MiB | 32 |
| 4 MiB | 4 MiB | 8 |
| 12 MiB | 12 MiB | 2 |
| 16 MiB | 16 MiB | 2 |

Precedence (documented on the field, on `large_slots()` and in `docs/design/chunk-store.md`): explicit `large_seals_in_flight` > budget rule > floor of 2.

Where the budget bound is not exact (documented):
- The budget counts object bytes; each slot adds 102 bytes (entry and tail). With 4 MiB chunks, 8 x (4 MiB + 102) is 816 bytes above 32 MiB.
- A budget below `2 x max_object` still gives 2 slots (the floor).
- With 1 MiB chunks (and the default sizes), a writer can now have up to 32 upload threads and 32 large PUTs at once (was 2). The RAM of those slots stays at about 32 MiB.

### Tests

- `big_objects.rs` `large_slots_follow_the_byte_budget`: defaults (`None`, 32 MiB, 32 slots), `for_chunk_max` of 64 KiB / 1 / 4 / 12 / 16 MiB gives 32 / 32 / 8 / 2 / 2 with `slots x max_object <= budget`; overrides 1, 2, 3, 64 win; budget 64 MiB gives 16, budget 1 MiB gives 2. `for_chunk_max_follows_the_chunk` now asserts `None` and 2 slots for 16 MiB.
- `profile_tests.rs` `the_large_slots_follow_the_max_chunk_of_the_profile` (through the chunk-store front, `ChunkStore::on_mem_tuned`): profiles 256K/512K/1M -> 32, 256/1024/4096 -> 8, 1M/4M/16M -> 2; the default profile -> `max_object` 1 MiB, 32 slots, and its max chunk is below `large_object_min`; overrides 1/2/3 win.
- `seal.rs` (on the `LargeGate` backend and the manual clock; the gate now also counts the bytes of large pack writes in flight and their peak): `the_large_bytes_in_flight_stay_in_the_budget` (budget 7000, `max_object` 2000 -> 3 slots; 6 puts of 2000 bytes from one thread; 3 parked, 3 upload threads, the 4th put waits off the clock; peak pack bytes in flight > 4000 and <= 7000 + 3 x 102), `a_small_budget_still_gives_two_large_slots` (budget 1000 -> 2), `an_explicit_large_slot_count_wins_over_the_budget` (budget gives 8, `Some(2)` gives 2 parked, peak <= 2 x 2102). A mutation run (override ignored in `large_slots()`) fails the override test. No new real-time wait.
- `cargo test -q -p storage-engine -p chunk-store`: 629 passed, 0 failed, 5 ignored (exit 0). `cargo clippy -q -p storage-engine -p chunk-store --all-targets`: no warning. `cargo check -q --workspace --all-targets`: exit 0. No Docker run in this step (57-09/57-11 run it). The Linux memory bound of `big_objects` uses `large_slots()`; for 4 MiB chunks it grows from 2 to 8 slots (bound about 160 MiB); for 16 MiB chunks it is unchanged (2 slots).

### A/B with the new default (commit 1720bf4a for the data)

Binary: release build of 9b8f7f3b, copied to the scratchpad; no cargo command ran during the run.

```text
BIN=<first_commit_ab of 9b8f7f3b> AB_ROUNDS=3 AB_DELAYS=40 AB_JOBS="1 4" timeout 1800 scripts/upload-slots/ab.sh run .planning/phases/57-branch-open-at-scale/runs/upload-budget
```

12 runs, interleaved, mem backend, 1 GiB, dirty tree false, no `--large-slots` and no `--background-uploads` flag (build defaults: switch on, 8 slots for 256/1024/4096). Load1 39.7 to 52.4 (higher than the 57-07 run at jobs 4: 26 to 32).

| jobs | profile | first commit ms: median [min-max] | max in flight |
|---|---|---|---|
| 1 | 4/8/32 | 7871 [6722-8985] | 1 |
| 1 | 256/1024/4096 | 4658 [4656-4831] | 8 |
| 4 | 4/8/32 | 3876 [3040-3908] | 2 |
| 4 | 256/1024/4096 | 4156 [4141-4208] | 8 |

Ratio at +40 ms; the range is min(big)/max(base) to max(big)/min(base), computed by script from the JSON files:

| jobs | 57-07 default (on, 2 slots) | 57-07 on, 8 slots | new default (budget, 8 slots) | range of the new ratio |
|---|---|---|---|---|
| 1 | 1.88 | 0.70 | **0.59** | 0.52-0.72 |
| 4 | 4.30 | 1.40 | **1.07** | 1.06-1.38 |

- `max in flight` = 8 on the 256/1024/4096 rows: the default resolved to 8 slots.
- At jobs 4 the time of 256/1024/4096 (4156 ms) is close to the 57-07 run with 8 slots (4014 ms). The ratio is lower mainly because 4/8/32 ran slower in this run (3876 ms against 2868 ms in 57-07, at a higher load). With the 57-07 4/8/32 median, the ratio would be 4156 / 2868 = 1.45: still below 1.5, with a thin margin.
- The run was made once; no re-run.

### Docs

`docs/design/chunk-store.md`, section "Uploads of large chunks (#709)": the "Slots" rule uses `large_slots()`, a new "Slot count" rule with the budget, the override, the floor and a table by max chunk; a new subsection "Budget" with the command, the table and the ratio of this run. `crates/storage-engine/LONG-TESTS.md`: the bound uses `large_slots()` (2 slots for 16 MiB, 8 for 4 MiB). `scripts/upload-slots/ab.sh` and `first_commit_ab.rs`: the help text names the override and the budget.

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/chunk-store.md | edit | yes | n/a (written in STE in one pass; no draft to compare) |
| crates/storage-engine/LONG-TESTS.md | edit | yes | n/a |

`python3 -I scripts/docs-check.py pages docs/design/chunk-store.md`: ok. The 4 rows of the new run table are on the page byte for byte.

### Commits

- 9b8f7f3b feat(57-07): large upload slots from a 32 MiB byte budget per writer
- 1720bf4a docs(57-07): slot count from the 32 MiB budget and the A/B of the new default
- the docs commit of this addendum and REQUIREMENTS.md comes after.
