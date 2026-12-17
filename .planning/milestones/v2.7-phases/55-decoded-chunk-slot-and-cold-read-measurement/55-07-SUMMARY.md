---
phase: 55-decoded-chunk-slot-and-cold-read-measurement
plan: 07
subsystem: read path (slots, read buffers, allocator)
status: complete
tags: [READ-04, READ-05, slots, pools, macos, memory, review, debug]
requires: [55-03, 55-04, 55-05]
provides:
  - "pools = off keeps the decoded-chunk slot (plain allocations)"
  - "a slot owner keeps its last 8 chunks (DEFAULT_SLOT_CHUNKS, Slots::with_chunks, Buffers::with_slots)"
  - "one fetch for each slot owner and chunk; the waiters get the chunk of that fetch (SlotOwner::lookup, FetchClaim, SlotStats::waits)"
  - "the slot keeps the small chunk that a READ ends in, as an exact copy (Buffers::copy_exact)"
  - "alloc_tune::MapBig: on macOS each block above the largest read buffer class is its own mmap (the slicefs binary only)"
  - "alloc_tune::footprint, alloc_tune::map_big::stats"
  - "the fixes of the Phase 55 code review (55-REVIEW.md)"
key-files:
  created:
    - .planning/debug/55-slot-pools-macos-memory.md
    - .planning/phases/55-decoded-chunk-slot-and-cold-read-measurement/55-REVIEW.md
    - crates/slicefs/tests/big_alloc_tests.rs
  modified:
    - crates/storage-engine/src/slots.rs
    - crates/storage-engine/src/buffers.rs
    - crates/storage-engine/src/lib.rs
    - crates/chunk-store/src/file.rs
    - crates/chunk-store/tests/read_slot.rs
    - crates/chunk-store/tests/read_plan.rs
    - crates/slicefs/src/alloc_tune.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/content.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/config.rs
    - crates/slicefs/src/opener.rs
    - crates/slicefs-cli/src/main.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/read_slot_tests.rs
    - crates/slicefs-cli/tests/follow_tests.rs
    - docs/user/config.md
    - research_notes/SliceFS IO performance/cold-read.sh
    - research_notes/SliceFS IO performance/cold-read-macos.sh
decisions:
  - "Owner, 2026-12-16: no performance measurements with 16 MiB chunks. No new 16 MiB timing rows and no 16 MiB timing tables. The proof of each fix is a counter test. The macOS memory check of a 2 and a 4 GiB file below gives memory and slot counters only."
  - "Orchestrator (reversible): pools = off must never make reads slower than the pre-R1 code, so the slot stays on with pools off (plain allocations)."
  - "A READ that misses a chunk that another READ of the same slot owner fetches now waits for that fetch and gets its chunk. This changes the 55-03 rule that a busy READ never waits: it waits only for the fetch of the chunk that it needs too, and never while it holds a claim of its own."
  - "A slot owner keeps up to 8 chunks (the most request workers of a mount), not 1. The 64 MiB cap of all slots is unchanged."
  - "macOS memory: the big buffers keep the size of their chunk; their frees go back to the system at once (MapBig, the macOS form of the glibc M_MMAP_THRESHOLD policy of alloc_tune). A reused set of big buffers (b6ac55a6) was reverted: its rounded sizes took the slot cap from the chunks (six files: 229 decodes for 44 chunks)."
---

# Phase 55 Plan 07: fixes of the 55-04/55-05 findings and of the code review

The three findings of 55-04 and 55-05 are fixed at the root, and so are the findings of the Phase 55 code review (`55-REVIEW.md` has a fix-status column). Each code fix has a RED test first and a counter-based proof. The owner dropped the 16 MiB measurements on 2026-12-16, so no new timing rows were made.

## Results

| Item | Root cause | RED / fix commits | Counter before | Counter after |
|---|---|---|---|---|
| 1. pools = off slower than before R1 | `Buffers::none()` (the key `pools = false`) had slots with a cap of 0, so each READ inside a big chunk fetched and checked the whole chunk again. Before R1 each reader kept its last chunk in every config. | 62836719 / 10d46ebd | 8 READs of 128 KiB in one big chunk, pools off: 8 decodes, 0 slot hits | 1 decode, 7 slot hits |
| 3a. macOS slot hits about half: READs out of order | The macOS FSKit READs are 1 MiB and come out of order (a trace: 6, 7, then 5 MiB). A slot owner kept one chunk, so a late READ put its chunk in place of the next one, and the READ after it fetched that chunk again. | 04ec0d6f / 17837e14 | Serial replay of the traced order, 64 MiB, 14 chunks: 32 decodes | 14 decodes (hits 45 -> 63) |
| 3b. READs in flight | READs on other workers that missed the same chunk while one READ fetched it each fetched it too. | 11f078f0 / 11c1f6e4 | Two READs in flight, one 16 MiB chunk: 2 pack reads, 2 decodes | 1 pack read, 1 decode |
| 3c. waiters (review) | A waiter looked in the slots after the fetch; a chunk that did not stay there (rejected, evicted) was fetched again, one READ after the other. | 6890d640 / 97416a1e | 3 READs of one chunk, slot cap below its size: 3 decodes | 1 decode |
| 2. macOS daemon memory grows with the file size | Each fetch of a chunk above the largest read buffer class (1152 KiB) has a buffer of the size of its chunk, freed after its use. The macOS allocator keeps freed big blocks dirty (large cache) and grows its medium regions, so that memory stayed charged to the daemon and grew with the count of distinct chunks read. | a8f3bcaa / 21dc20c5 | 8 freed blocks of 9-16 MiB: 0 of 100 MiB back to the system | 100 of 100 MiB back |

The fix of item 2 at the first try, a reused set of big buffers (3104c22a / b6ac55a6), made the slots hold fewer chunks: six files of big chunks read in turn made 229 decodes for 44 chunks (27e8c3ef). It was reverted in 64c9cac8 (44 decodes again).

## Item 2: the proof of the cause and the fix

- **Differential.** Linux glibc has `M_MMAP_THRESHOLD` 128 KiB (`alloc_tune.rs`), so a big free is an munmap at once (VmHWM 36-54 MiB in 55-04). macOS has no such setting.
- **A C program with no SliceFS** (scratchpad, not in the repo): malloc, memset and free of 1-16 MiB blocks of random size, at most 6 live.

  | Rounds | Peak footprint, malloc/free | Max RSS, malloc/free | Peak footprint, mmap/munmap |
  |---|---|---|---|
  | 10 | 72 MiB | 72 MiB | - |
  | 100 | 155 MiB | 207 MiB | - |
  | 1000 | 203 MiB | 683 MiB | 92 MiB |
  | 4000 | 217-224 MiB | 992-1072 MiB | 96 MiB |
  | 16000 | 233 MiB | 1305 MiB | 96 MiB |

  The malloc footprint levels off near 230 MiB on this host (192 GiB of RAM); the RSS still grows. vmmap at 1000 rounds: MALLOC_LARGE 38.2 MiB live, MALLOC_LARGE (empty) 139.6 MiB dirty, MALLOC_MEDIUM (empty) 460.5 MiB resident: the signature of the daemon in 55-05. With mmap and munmap of each block the footprint is flat near the live blocks.
- **The fix (21dc20c5).** `alloc_tune::MapBig` is a global allocator: a block of at least `MAP_THRESHOLD` (one byte above the largest read buffer class, 1152 KiB) with an alignment of at most 4 KiB is its own anonymous mmap, and its free is an munmap. Each buffer keeps the size of its chunk (no size class), the pools and the slot accounting do not change, and it works with pools off. The `slicefs` binary sets it on macOS (`main.rs`); the library sets no global allocator, so a program that embeds SliceFS picks its own.
- **The process bound** (`big_alloc_tests`, with `MapBig`): the big buffers are at most the slot cap (64 MiB) plus, for each READ in flight, the READ, two max chunks and the read gap (4 x 33 MiB here, 196 MiB in all). Four threads read four files of big chunks at the same time, two passes of 256 MiB: the live peak of the big blocks is 91-95 MiB above the start, the same after pass 1 and pass 2, with pools on and with pools off. The four constraints of the review (b) hold: sizes close to the chunk, pools off, a tested bound with READs in flight, no size class.

## macOS memory check after the fixes (memory and slot counters only)

`cold-read-macos.sh` with `ROUNDS=1 PROFILES=1024/4096/16384 CORPORA=rand CFGS=on`, `MIB=2048` and `MIB=4096`, release binary of aacdb3dc (all code fixes of 55-07), output in the scratchpad only. Only the memory and the slot counters are reported here; the time fields of these rows are not results (owner stop of 16 MiB measurements), and nothing was appended to `cold-read-macos-raw.txt`.

| File | Code | Peak footprint | Max RSS | Slot hits / misses (hit rate) | Waits |
|---|---|---|---|---|---|
| 1024 MiB | 55-05 | 237 MiB | 894 MiB | - | - |
| 2048 MiB | 55-05 (diagnostic probe) | 276 MiB | 1085 MiB | 978 / 1502 (39 %) | - |
| 2048 MiB | 55-07 | 89 MiB | 93 MiB | 2038 / 447 (82 %) | 535 |
| 4096 MiB | 55-07 | 99 MiB | 103 MiB | 4075 / 872 (82 %) | 2105 |

- The footprint is 89 and 99 MiB for 2 and 4 GiB: +10 MiB for twice the bytes (before: +39 MiB from 1 to 2 GiB, and 276 MiB at 2 GiB). Both are far under the process bound of the big buffers (196 MiB). Two points cannot prove a strict plateau; the in-process test proves that the live big buffers do not grow from pass 1 to pass 2.
- The max RSS is now the footprint (+4 MiB): no freed MADV_FREE pages are left in the RSS (before: 1085 MiB at 2 GiB).
- The slot misses are the count of chunks (447 for 2 GiB, about 4.6 MiB for each chunk; `kept` = misses), so each chunk is fetched once. The hit rate is 82 % (before: 39 % at 2 GiB, about 48 % at 256 MiB): with 1 MiB READs and chunks of about 4.6 MiB, about 4 of 5 lookups of a chunk are hits. The waits are READs in flight that used the fetch of another READ.
- The 4 GiB row left an FSKit mount entry after its daemon ended; a forced unmount cleared it, and `stop_mount` now checks for it (1a3b74ce).

## The review fixes

See `55-REVIEW.md` (fix status) for each finding. In short:

- WR-01 (0fcb7ee1 / 6a4c0183): a follower frees the slot of an inode at the last handle of that inode on that view.
- WR-02, WR-03, IN-05, IN-06 (3561d1bc): the scripts stop a step as one process group, never delete into a live mount, bound each step on Linux and name the CPU that they count.
- IN-02 (d7478282 / bf463efb): readers-map entries drop after the map unlock (buffers freed under the lock at a full clear: 64 -> 0).
- IN-03, IN-09 (ca59c44d / 852001c1): a cold open uses the slot of the inode directly (owners for a first READ: 2 -> 1); `FileReader::drop_slot` is gone.
- IN-04 (c1efee7e): the two-READs test parks A inside its fetch, so B really misses; no 5 s assert.
- IN-08 (83e4e022 / 83022a6a): the default profile fetches each chunk once again (the slot keeps an exact copy of the chunk that a READ ends in); the Phase 54 bounds of `read_plan.rs` are back. 387 decodes for 387 chunks; extent bytes per MiB 1050323 (was about +10 % above that in 55-02).
- IN-01, IN-07 (aacdb3dc): texts.

## Correction of 55-05

On macOS only the dd pass reaches the daemon: the trace of a 64 MiB read shows 64 READs of 1 MiB for the dd and none for the cmp. The slot counts of 55-05 are for one pass of 256 MiB, not two.

## Diagnostic probes before the fixes (not result rows)

In `.planning/debug/55-slot-pools-macos-memory.md` only: the 64 MiB trace above, and a 2 GiB read with the code of 55-05 (peak footprint 276 MiB, max RSS 1085 MiB, `buffers misses` 1396, `slots kept` 1397). A 4 GiB probe then was stopped at the owner instruction.

## Checks

- `cargo test -p chunk-store -p slicefs -p slicefs-cli -p storage-engine -p pools` (host, macOS, code of c1efee7e): 149 test binaries ok, 2447 passed, 0 failed.
- `cargo clippy -q -p pools -p storage-engine -p chunk-store -p slicefs -p slicefs-cli --all-targets -- -D warnings`: exit 0 (only the old dead-code warnings of `vendor/fuser`).
- `scripts/time-inventory.sh --gate`: exit 0 (`unclassified=0 fixed-wait=0 unmarked=0`); `--self-test` 0.
- `bash scripts/storage-inventory.sh --gate`: exit 0 after e69dc5a1 (a rule for the `try_lock` of the readers-map test probe); `--self-test` 0.
- Linux FUSE through `scripts/docker-linux-test/run.sh` (`SLICEFS_TARGET_VOL=slicefs-target-54`): `cli-test read_slot_tests` 10 passed, `cli-test follow_tests` 20 passed, `cli-test read_buffers_tests` 3 passed, `smoke` exit 0 (with the fixture-v11 checks).
- `python3 -I scripts/docs-check.py pages docs/user/config.md`: `pages: ok`; the pools paragraph went through af:plain.
- `bash -n` of both cold-read scripts; the process-group stop of `run` checked under `/bin/bash` 3.2. `cold-read.sh` was not run in Docker (a benchmark; the owner stopped the 16 MiB measurements).
- Mutation checks: the multi-file test fails with the big set of b6ac55a6 (229 decodes); the out-of-order, two-READs, waiter, follower, owner, lock-probe and IN-08 tests each failed in their RED commits.

## Deviations

- The plan asked for new cold-read rows. The owner dropped the 16 MiB measurements on 2026-12-16; the counter tests are the proof, and the macOS check gives memory and slot counters only.
- The slot no longer keeps "one chunk per inode" (55-03): it keeps up to 8 for each inode, under the same 64 MiB cap, and also the small chunk that a READ ends in.
- With `pools = off` the big buffers are still new allocations; on macOS their frees go back to the system through `MapBig`.
