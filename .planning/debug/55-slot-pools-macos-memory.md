---
status: resolved
trigger: "Phase 55 deferred findings: (1) pools=off with 16 MiB chunks slower than before R1; (2) macOS daemon memory of one cold read grows with file size; (3) macOS slot hits only about half"
created: 2026-12-16T00:00:00Z
updated: 2026-12-16T23:59:00Z
---

## Current Focus

hypothesis: all four causes confirmed and fixed (see Resolution)
test: counter tests, RED before each fix
expecting: done
next_action: none; the owner dropped the 16 MiB measurements on 2026-12-16, so no mount rows follow

## Symptoms

expected: (1) pools=off never slower than the pre-R1 code; (2) per-file daemon memory bounded, not O(file size); (3) slot hit rate on macOS close to Linux for sequential reads
actual: (1) Linux ro mount text 96.1 ms/MiB vs 31.2 before, random 28.4 vs 17.7; (2) macOS peak footprint 83/180/212/237 MiB for 64/256/512/1024 MiB files, vmmap 156 MiB MALLOC_LARGE (empty) dirty; (3) macOS slots_hits 137-151 vs misses 147-163 per 2 x 256 MiB; Linux 3983-3997 hits vs 202-232 misses
errors: none (performance and memory)
reproduction: research_notes/SliceFS IO performance/cold-read.sh (Linux, run.sh cold-read) and cold-read-macos.sh (FSKit), profile 1024/4096/16384
started: (1) since 55-03 (pools key also switches the slot); (2)(3) first macOS measurement 55-05

## Eliminated

## Evidence

- timestamp: 2026-12-16
  checked: crates/storage-engine/src/buffers.rs, crates/slicefs/src/app.rs
  found: Buffers::none() = { NoBuffers, Slots::none() } and App picks it for pools=false; Slots::none() has cap 0, so every put is rejected
  implication: pools=off has no decoded-chunk slot at all
- timestamp: 2026-12-16
  checked: git show d695abdf:crates/chunk-store/src/file.rs (pre-R1)
  found: FileReader had `chunk: Option<(ObjectId, Vec<u8>)>`, kept for every config
  implication: pre-R1 pools=off kept the last chunk per reader; R1 pools=off does not
- timestamp: 2026-12-16
  checked: crates/pools/src/lib.rs ByteClasses::take, BUFFER_CLASSES [192 KiB, 1152 KiB]
  found: a take above 1152 KiB is `Vec::with_capacity(min_len)` (a miss) and is dropped on give
  implication: each fetch of a 1-16 MiB chunk is a fresh malloc and a free; macOS rows show buffers misses ~= slots kept (~150 per 2 x 256 MiB)
- timestamp: 2026-12-16
  checked: crates/slicefs/src/alloc_tune.rs
  found: Linux glibc gets M_MMAP_THRESHOLD 128 KiB (a big free is an munmap at once); macOS gets no tuning
  implication: differential between Linux (VmHWM 36-54 MiB) and macOS (footprint up to 237 MiB): the allocator policy of big frees
- timestamp: 2026-12-16
  checked: sysctl hw.memsize
  found: 206158430208 (192 GiB)
  implication: if libmalloc keeps freed large blocks dirty up to memsize >> 10, the limit is 192 MiB on this host
- timestamp: 2026-12-16
  checked: diagnostic probe, SLICEFS_FUSE_TRACE=1, FSKit ro mount, 64 MiB random file, profile 1024/4096/16384, pools on (scratchpad probe1, not a result row)
  found: 64 READs of exactly 1 MiB, 4-5 in flight, out of order (e.g. 6 MiB, 7 MiB, then 5 MiB; 12 MiB, 13 MiB, then 9 MiB); slots hits=31 misses=45 kept=41; buffers misses=43 dropped=41
  implication: macOS READ is 1 MiB (Linux 128 KiB); a 1-4 MiB chunk is touched by 2-5 READs, several of them in flight at once and out of order; kept=41 fetches of big chunks for a 64 MiB file is more than its chunk count (avg chunk ~2.3 MiB from the Linux miss counts: ~28)
- timestamp: 2026-12-16
  checked: diagnostic probe, same, 2 GiB file (before the owner stop of 16 MiB measurements; not a result row)
  found: peak footprint 276 MiB, max RSS 1085 MiB; slots hits=978 misses=1502 kept=1397; buffers misses=1396 dropped=1392
  implication: footprint still grows past 1 GiB (237) at 2 GiB (276); about 1400 fresh big allocations, each freed; the 4 GiB probe was stopped at the owner instruction (no 16 MiB measurements)
- timestamp: 2026-12-16
  checked: item 1 RED test pools_off_decodes_a_big_chunk_once_across_reads (App with pools=false)
  found: 8 READs of 128 KiB in one big chunk -> decodes 8, slot hits 0 misses 8; after fix 10d46ebd: decodes 1, hits 7
  implication: item 1 root cause confirmed and fixed
- timestamp: 2026-12-16
  checked: serial replay (one thread, one FileReader) of the 64 traced macOS READ offsets (1 MiB each) on a 64 MiB noise file, profile 1/4/16 MiB (14 chunks, all > 1 MiB)
  found: sequential order: decodes 14, hits 63, misses 14; traced order: decodes 32, hits 45, misses 32
  implication: item 3 is mostly not concurrency: with one chunk per slot owner, a READ that arrives late for the chunk before the newest one evicts the newest, and the next READ fetches the newest again (boundary thrash); the out-of-order READ arrival alone more than doubles the fetches
- timestamp: 2026-12-16
  checked: standalone C program (no SliceFS), malloc + memset + free of 1-16 MiB blocks of random size, at most 6 live, N fetches; /usr/bin/time -l and vmmap --summary
  found: peak footprint 72/155/203/217 MiB and max RSS 72/207/683/1072 MiB for N = 10/100/1000/4000; with a fixed reused set of 6 x 16 MiB: 92 MiB (N=100) and 101 MiB (N=4000); vmmap at N=1000: MALLOC_LARGE 38.2 MiB live, MALLOC_LARGE (empty) 139.6 MiB dirty, MALLOC_MEDIUM (empty) 460.5 MiB resident
  implication: item 2 root cause: macOS libmalloc keeps freed 1-16 MiB blocks (large cache dirty, medium regions MADV_FREE) and the kept memory grows with the count of malloc/free pairs, up to a limit of the allocator, not of SliceFS. The same vmmap signature as the SliceFS daemon. A fixed reused set stays flat.

- timestamp: 2026-12-16
  checked: replay test with 2/3/4 chunks per owner (Slots::with_chunks), and with every fetched big chunk put
  found: k=2: 16 decodes, k=3/4: 15 (only the last fetched big chunk was put); with all big chunks put and 8 per owner: 14 = chunk count (commit 17837e14)
  implication: item 3 boundary thrash fixed
- timestamp: 2026-12-16
  checked: RED test two_reads_that_miss_one_chunk_fetch_it_once (MemShared::hold_reads parks A's pack read)
  found: B read the pack too: 2 parked pack reads, 2 decodes; after 11c1f6e4 (FetchClaim, single fetch per owner and chunk): 1 pack read, 1 decode, hits 1 misses 1 waits 1
  implication: item 3 concurrent duplicate fetch fixed

- timestamp: 2026-12-16
  checked: RED test a_long_read_of_big_chunks_makes_no_new_big_buffer (5 passes of 1 MiB READs over 128 MiB of big chunks)
  found: before: 31 new buffers per pass (+93 in the last 3 passes); after b6ac55a6: 8 big buffers in all, 0 new and 0 freed in the last 3 passes, live peak 80 MiB; with the big set off the test fails (mutation check)
  implication: item 2 fixed at the cause: no malloc/free per big chunk

- timestamp: 2026-12-16
  checked: six files of big chunks read in turn with the big set of b6ac55a6 (test 27e8c3ef)
  found: 229 decodes for 44 chunks, 0 slot hits: the reused buffers were rounded up to the largest size, and the slots count capacity, so 4 chunks fit under 64 MiB; strict power-of-two classes: 89 decodes and the idle set freed buffers again
  implication: a reused set of mixed-size buffers cannot be both small and free of mallocs; reverted in 64c9cac8
- timestamp: 2026-12-16
  checked: C probe with mmap/munmap of each block (no SliceFS)
  found: peak footprint 92 / 96 / 96 MiB at 1000 / 4000 / 16000 rounds (malloc/free: 203 / 224 / 233)
  implication: the cause is "big frees go to libmalloc", not "a malloc per chunk"; fix = keep exact sizes and give big frees back to the system (MapBig)
- timestamp: 2026-12-16
  checked: big_alloc_tests (RED a8f3bcaa, fix 21dc20c5)
  found: 8 freed 9-16 MiB blocks: 0 of 100 MiB back to the system with the system allocator (3 of 3 runs), 100 of 100 with MapBig; process bound with 4 READs in flight: live peak 91-95 MiB above the start, the same after pass 1 and 2, pools on and off
  implication: item 2 fixed in process

## Resolution

root_cause: "(1) Buffers::none() (pools=false) had slots with a cap of 0, so each READ inside a big chunk fetched it again; (3a) one chunk per slot owner and out-of-order macOS READs (1 MiB, 4-5 in flight) made a late READ evict the next chunk; (3b) READs in flight that missed the same chunk each fetched it; (3c, review) a waiter looked in the slots, not in the result of the fetch; (2) each chunk buffer above 1152 KiB is freed after its use, and the macOS allocator keeps freed big blocks dirty, so the footprint grew with the count of distinct chunks read"
fix: "10d46ebd pools=off keeps the slot; 17837e14 8 chunks per owner; 11c1f6e4 one fetch per owner and chunk; 97416a1e waiters get the chunk of the fetch; 21dc20c5 MapBig (macOS: each block above the largest read buffer class is its own mmap)"
verification: "RED then GREEN counter tests for each item; see 55-07-SUMMARY.md for the counters and the macOS check of a 2 and a 4 GiB file (memory and slot counters only; no 16 MiB timing rows, owner stop 2026-12-16)"
files_changed: [crates/storage-engine/src/slots.rs, crates/storage-engine/src/buffers.rs, crates/storage-engine/src/lib.rs, crates/chunk-store/src/file.rs, crates/slicefs/src/alloc_tune.rs, crates/slicefs-cli/src/main.rs, crates/slicefs/src/app.rs, crates/slicefs/src/config.rs, crates/slicefs-cli/src/cli.rs, docs/user/config.md]
