---
phase: 57-branch-open-at-scale
plan: 02
subsystem: storage-engine
tags: [upload-slots, tuning, ab-bench, first-commit, large-chunks, bopen-05]

requires: []
provides:
  - "Tuning::large_seals_in_flight (default 2): a separate upload slot count for one-entry packs of large objects"
  - "scripts/upload-slots/ab.sh + crates/chunk-store/examples/first_commit_ab.rs: interleaved first-commit A/B on a backend that really waits for each request"
  - "the D14 facts: how many threads put, and what limits the uploads in flight"
affects: [57-07]

actuals:
  tokens: 14200
  tasks: 3
  commits: 9

plan_head_before: d3323bcf60c051334863bdc19ae78df73dae38f3
plan_head_after: a911e56bf936b90ed09c97d648d14d06515715bd

tech-stack:
  added: []
  patterns: ["a class-aware slot count in Tuning, injectable (no flag, no format change)", "a gate backend that parks writes by pack size (LargeGate in seal.rs)"]

key-files:
  created:
    - crates/chunk-store/examples/first_commit_ab.rs
    - scripts/upload-slots/ab.sh
    - scripts/upload-slots/table.py
    - .planning/phases/57-branch-open-at-scale/runs/upload-before/
    - .planning/phases/57-branch-open-at-scale/runs/upload-before-dir/
    - .planning/phases/57-branch-open-at-scale/runs/upload-slots/
    - .planning/phases/57-branch-open-at-scale/runs/upload-slots-direct/
  modified:
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/tests/seal.rs
    - crates/storage-engine/tests/big_objects.rs
    - crates/storage-engine/LONG-TESTS.md

key-decisions:
  - "Default large_seals_in_flight stays 2 (the plan rule: no slot value differs from 2 outside the [min-max] ranges in the file-writer A/B)"
  - "The primary A/B uses the mem backend (request wait only); the dir backend is run too, as a separate folder"
  - "The file-writer lock (WINDOW) is reported, not changed: it is the D14 decision of the owner"

requirements-completed: []

status: complete
---

# Phase 57 Plan 02: Upload slots for large one-entry packs Summary

A separate slot count `Tuning::large_seals_in_flight` (default 2) for one-entry packs of large objects, with tests and memory bounds; and a measurement that shows that, through the file writer, no slot count raises the uploads in flight, because a process-wide lock in `FileWriter::cut` holds the whole put of a big chunk, upload included.

**BOPEN-05 is not complete.** The slot change is done and tested, but the first commit with 256/1024/4096 is still 5.4x to 14x slower than with 4/8/32 at +40 ms, and no slot value changes it. `requirements-completed` is empty on purpose: plan 57-07 and the owner answer to D14 decide the rest.

## Headline for D14 (count of putting threads during the first commit)

- **One putting thread** in: `import` (one scan thread), a `seed` with `--jobs 1`, and the one-file bench (#709 case). Measured: `put_threads_writing` = 1, `max_in_flight` = 1.
- **Several putting threads** in: `seed` (N workers plus the apply thread, N = `--jobs`, default CPU count at most 8) and a writable mount (FUSE request workers, one flusher thread, one `root commit` thread). Measured with 4 workers: `put_threads_writing` = 4, but `max_in_flight` = 1 in 10 of the 12 runs at 40 ms and 2 in the other 2 (the cause of those 2 was not examined), not 4.
- **Why (for the chunk streams of `seed` workers, `import` and the FUSE streaming writers):** `FileWriter::cut` holds the process-wide mutex `WINDOW` (`crates/chunk-store/src/file.rs:163`, taken at `:317`, held to the end of `store.put` at `:320`) for each chunk of a profile whose chunk is above 1 MiB (`SHARED_WINDOW_ABOVE`, `:155`). With 256/1024/4096 (max chunk 4 MiB) this is every full-size chunk. The upload of a large pack runs inside that `put` (`writer.rs:1284`, `return self.upload(job)`), so one chunk upload of such streams runs at a time in the whole process. The upload does not read the window: `store_in` first copies the stored bytes into the sealed buffer (`writer.rs:1270-1271`), so the lock is held across the upload only because `put` includes the upload. A larger slot count has nothing to fill. This is not in research F12 (F12 predicted that several threads can fill the slots).
- Putting the objects straight into `ChunkStore::put` (no file writer, `--direct`) removes the lock: at +40 ms with 4 threads `max_in_flight` is 2, 4, 4 and the first commit takes 8.7 s, 4.5 s, 4.6 s for slot values 2, 4, 8. So the slot count works when the lock is not in the way.

## Putting threads

Per production flow, the threads that call a put during a first commit (file:line of the thread and of the put):

| Flow | Threads that put | Where |
|---|---|---|
| `seed` | `--jobs` workers (default `default_jobs()` = CPU count, at most 8), one regular file at a time each; plus the apply thread (metadata nodes); the committing thread runs `sync` and `publish_snapshot_tag` | workers: `seed.rs:730-733` (`work` at `:756`, `store_file` -> `content::put_reader`, `content.rs:442`); default: `seed.rs:146-148`; apply: `seed.rs:739`; commit: `seed.rs:313` (`wait_for_upload_slots`), `:473` |
| `import` | 1 (the scanning thread puts file data, nodes and the commit); no thread is spawned in `import.rs` or `tar/` | `import.rs:150-170` (`build_tree`), put at `:239` |
| writable mount (data) | each FUSE request worker that writes a streaming file puts on its own thread (as many as the pool has busy workers, `--workers`, `mount.rs:698-700`); 1 flusher thread (`slicefs-flusher`) puts through `flush_step` -> `step_io` -> `content::splice`, one target at a time | stream: `filesystem.rs:3046-3051`; flusher: `flusher.rs:78-96`, `filesystem.rs:3297` |
| `root commit` on a live mount | 1 thread (`slicefs-ctl`) uploads the open pack in `fs.content().sync()`; the writers above go on | `ctl.rs:315`, `commit_timer.rs:104` |
| the bench (`first_commit_ab`) | `--jobs` writer threads + the main thread (sync and tag) | `put_threads` = jobs + 1; `put_threads_writing` = jobs |

Which put paths meet `WINDOW` (`file.rs:317`), checked in the code:

- `seed` workers and `import`: `content::put_reader` (`content.rs:442-451`) -> `Stream::push` (`content.rs:387-390`, a `FileWriter`) -> `FileWriter::write` -> `cut` (`file.rs:300-320`): **yes**.
- FUSE streaming writers: `Stream::push` at `filesystem.rs:3051`: **yes**.
- The flusher: `content::splice` -> `chunk_store::file::splice` (`file.rs:1009`) puts re-cut chunks with `store.put` directly (`file.rs:1121`, zero chunk at `:1087`): **no**, it does not take `WINDOW`; it is one thread.
- The `seed` apply thread: metadata nodes through `StoreIo` -> `cs.put_kind` (`metadata/src/store_io.rs:109`), and manifest nodes of `FileWriter::put_node` (`file.rs:360-361`, called after the window is released): **no**. This is a path by which a second upload can overlap one that holds `WINDOW` (ordinary packs of nodes), which fits the 2 runs with `max_in_flight` = 2.

## D14 input

Facts only. Before = `runs/upload-before` (commit of the binary b535b229, mem backend, 1 GiB, 3 rounds interleaved). After = `runs/upload-slots` (commit 0d772408). Ratio = median first-commit time of 256/1024/4096 over the one of 4/8/32 at the same point. Gap = ratio of 1.5 or more.

At +40 ms (mem backend), file writer:

| jobs | slots | 4/8/32 ms median [min-max] | 256/1024/4096 ms median [min-max] | ratio | `max_in_flight` (256) | `put_threads` (writing) |
|---|---|---|---|---|---|---|
| 1 | before (default) | 5705 [5153-5882] | 30741 [30374-30746] | 5.39 | 1 | 2 (1) |
| 1 | 2 | 5038 [4851-5063] | 30220 [30097-30345] | 6.00 | 1 | 2 (1) |
| 1 | 4 | 5038 [5013-5053] | 30204 [30179-30457] | 5.99 | 1 | 2 (1) |
| 1 | 8 | 5063 [4866-5102] | 30269 [30217-30460] | 5.98 | 1 | 2 (1) |
| 4 | before (default) | 2380 [2205-2920] | 30019 [29845-30282] | 12.61 | 1 | 5 (4) |
| 4 | 2 | 2187 [2162-2203] | 29852 [29803-29948] | 13.65 | 1 or 2 (differs) | 5 (4) |
| 4 | 4 | 2163 [2105-2220] | 29881 [29688-29957] | 13.81 | 1 or 2 (differs) | 5 (4) |
| 4 | 8 | 2116 [2086-2244] | 29846 [29646-29874] | 14.11 | 1 | 5 (4) |

- The before run **does show a gap**, but not about 2x: 5.39 (jobs 1) and 12.61 (jobs 4) at +40 ms. At 0 ms it is 0.91 (jobs 1: no gap) and 1.55 (jobs 4: a gap). The 2x of #709 is not reproduced as a number; the bench has 573 pack PUTs for 1 GiB with 256/1024/4096 against 34 with 4/8/32 (17x), and random data that is cheap to hash.
- The jobs-1 ratio did **not** change with the slot value (6.00, 5.99, 5.98; the ranges overlap). This is what F12 predicted.
- A gap is **still there at jobs 1 and at jobs 4** after the change, at every slot value.
- Where the gap at jobs 1 comes from: waits for uploads. `max_in_flight` is 1; the time at +40 ms minus the time at 0 ms is 30741 - 3639 = 27.1 s, for 573 PUTs (about 47 ms each, 40 ms of it the wait). On the **dir backend** (`runs/upload-before-dir`, 256 MiB) a gap of 5.53 (jobs 1) and 9.37 (jobs 4) exists already at 0 ms: 143 packs took 9.9 s, about 69 ms a pack, which is the local fsync of each pack (macOS full fsync), not a wait of the S3 kind. At +40 ms the dir ratios are 6.95 (jobs 1) and 11.34 (jobs 4).
- The slot count does **not** change the jobs-4 time through the file writer (see `WINDOW` above). Past the file writer (`runs/upload-slots-direct`, 1.5 MiB objects, 512 MiB, +40 ms):

| jobs | slots | first commit ms median [min-max] | `max_in_flight` |
|---|---|---|---|
| 1 | 2 / 4 / 8 | 17304 [17278-17312] / 17310 [17296-17341] / 17324 [17273-17334] | 1 / 1 / 1 |
| 4 | 2 | 8731 [8730-8738] | 2 |
| 4 | 4 | 4540 [4525-4556] | 4 |
| 4 | 8 | 4638 [4538-4672] | 4 |

Limits of these facts: one machine (macOS x86_64, 32 cores) with a load of 8 to 20 during the runs (each table row has its load range); the mem backend wait is `thread::sleep` of 40 ms; the first commit of the bench is a `sync` plus a plain tag (`publish_tag`) of a file root, not the `seed` publish path (`publish_snapshot_tag`); its PUTs are the packs plus 1 or 3 `snap_write` calls (573 or 575 PUTs for 572 packs) and `gets` is 0. The plan rule for the default (below) uses only the file-writer run.

## Default of `large_seals_in_flight`

Rule (plan Task 3): the smallest slot value whose median first-commit time at +40 ms and jobs 4 is inside the [min-max] range of the best value at the same point; if no value differs from 2 outside the ranges, keep 2. At jobs 4 and 40 ms the medians are 29852, 29881, 29846 for 2, 4, 8 and each lies inside the range of the others. **No value differs from 2: the default stays 2.** (The direct run would pick 4 for 4 threads, but the file writer cannot use it today; each slot of 4 costs one buffer of `max_object + 102` bytes, 16 MiB + 102 at 16 MiB chunks.)

## What was built

- `Tuning::large_seals_in_flight` (`store.rs`, default 2, `for_chunk_max` keeps it): the doc says what it counts, the RAM per slot (`max_object + ENTRY + TAIL`) and that `seals_in_flight` no longer counts large packs.
- `writer.rs`: `Sealed.large`; `store_in` checks a large put against `large_seals_in_flight` and a full ordinary or small pack against `seals_in_flight`; `flush` seals the open packs although large slots are full and waits for packs of both kinds; `wait_slot` retries a failed pack of its own kind; `check_tuning` refuses 0.
- Tests (`seal.rs`, `LargeGate` backend, `ManualClock`, no new real-time wait): three large uploads in flight at once from three threads, the fourth large put waits (`slot_waits` grows) and gives `Busy` after `slot_wait`; an ordinary pack seals and is durable while the three large slots are full, with no wait; `flush` returns only when large and ordinary packs are durable; 0 is a bad tuning. `big_objects.rs`: the default of the new field, the bound with the term `large_seals_in_flight x (max_object + 102)`, and a case with 4 MiB chunks.
- Linux check of the memory bound (the assertion runs on Linux only): `cargo test -p storage-engine --test big_objects big_objects_memory_256mib` in the `slicefs-fusetest` container: 16 MiB chunks grew 64 MiB, 4 MiB chunks grew 20 MiB; both pass (bound about 288 MiB).

## Commands of the A/B runs

All from the repo root; the binary was a release build copied out, so the build did not move during a run.

```text
# before, mem backend (runs/upload-before): defaults = 1 GiB, 3 rounds, delays "0 40", jobs "1 4", profiles "4/8/32 256/1024/4096"
BIN=<release first_commit_ab of b535b229> timeout 3600 scripts/upload-slots/ab.sh run .planning/phases/57-branch-open-at-scale/runs/upload-before
# before, dir backend (runs/upload-before-dir)
BIN=<same> AB_BACKEND=dir AB_BYTES=268435456 AB_JOBS="1 4" timeout 3000 scripts/upload-slots/ab.sh run .planning/phases/57-branch-open-at-scale/runs/upload-before-dir
# after (runs/upload-slots)
BIN=<release first_commit_ab of 0d772408> AB_LARGE_SLOTS="2 4 8" timeout 5400 scripts/upload-slots/ab.sh run .planning/phases/57-branch-open-at-scale/runs/upload-slots
# past the file writer (runs/upload-slots-direct)
BIN=<same> AB_PROFILES=256/1024/4096 AB_DIRECT=1572864 AB_BYTES=536870912 AB_LARGE_SLOTS="2 4 8" timeout 3000 scripts/upload-slots/ab.sh run .planning/phases/57-branch-open-at-scale/runs/upload-slots-direct
```

Each folder has `command.txt` (settings and commit), `order.txt` (the interleaved order of the runs), one JSON for each run and `table.md`. No profile with 16 MiB chunks was run (the script refuses `MAX` = 16384; checked with `AB_PROFILES="4/8/32 1024/4096/16384"`: exit 2).

## Deviations from Plan

**1. [Rule 3 - Blocking] mem backend as the primary A/B.** The plan's example default is `dir`. On this macOS machine the dir backend costs about 69 ms for each pack in a local full fsync (143 packs in 9.9 s at 0 ms), so it measures the disk, not the request wait that #709 is about. `ab.sh` takes `AB_BACKEND` (default `mem`); the dir run is committed too (`runs/upload-before-dir`, smaller: 256 MiB). The example's own default stays `dir`.

**2. [Scope, additive] `--direct` and the `runs/upload-slots-direct` run.** Not in the plan. The before run showed `max_in_flight` = 1 with 4 putting threads; the cause (the `WINDOW` lock) was found with `sample` on the running bench, and the direct run shows that the new slot count works when the lock is not in the way. This is the fact D14 needs; the lock itself is not changed here (a change of memory design: one copy of a big window in the whole process, `file.rs:152-163`; a decision for the owner, with D14).

**3. [Plan wording] `front_bounded_memory.rs` and `s3_front_tests.rs` are unchanged.** The plan names their formulas for the new term "where large objects are put". Those tests put 8 KiB objects with the default profile (max object 1 MiB), so no large pack exists and the new slots hold no buffer. `front_16mib_chunks_8_writers_stay_below_512mib` has no slot formula; its 512 MiB limit is asserted on Linux only, so it was run in the `slicefs-fusetest` container (`cargo test -p chunk-store --test front_bounded_memory -- --nocapture front_16mib_chunks_8_writers`): `BIGCHUNK peak_rss_mib=380 grew_mib=375`, test passed (limit 512). It was not run on the commit before this plan, so there is no before number. `front_bounded_memory` passes on macOS and `s3_front_tests` builds.

**4. [Test design] RED of `a_large_put_gives_busy_after_slot_wait`.** While the new field was not read, the second large put parked in the gate on the main thread and the test hung until the watchdog. The other three tests failed on their checks (`parked large writes: 2, wanted 3`, `packs: 0`, and the missing `BadInput`). The commit message says so.

**5. [Rule 1 - own bug, fixed in the same task] `packs` of the mem backend.** First version of the bench counted packs from files; the mem backend has none. It now counts `SharedPacks::write` calls (commit b535b229).

## Known Stubs

None.

## Threat Flags

None. No store index object is written, read or registered by this plan. T-57-04 (memory): the term `large_seals_in_flight x (max_object + 102)` is in the tests and in `LONG-TESTS.md`; 0 is refused. T-57-05: each JSON has commit, dirty flag, machine and load; the command and order are in each folder. T-57-06: the gate test shows `Busy` after `slot_wait` for a large put.

## Self-Check: PASSED

- Files found: `first_commit_ab.rs`, `ab.sh` (mode 100755), `table.py`, the four `table.md` files, `store.rs`, `writer.rs`, `seal.rs`.
- Commits found as ancestors of HEAD: b535b229, e1c47970, 63e229ba, d03abe4c, 22871c0c, 0d772408, 7b921619, c1e040fd, a911e56b (9 commits, measured with `git rev-list --count d3323bcf..HEAD`; the docs commit of this SUMMARY comes after).
- `cargo test -p storage-engine` passes (all targets); `cargo test -p chunk-store --test front_bounded_memory` passes; `cargo test -p slicefs-cli --test s3_front_tests --no-run` builds; `cargo check --workspace --all-targets` is clean; `grep -v '^ *//' seal.rs | grep -c thread::sleep` prints 1 (the existing `until`).
- Not done on purpose: `state advance-plan` (the pointer of STATE.md is on Phase 62), `requirements mark-complete` (BOPEN-05 is not met).
