---
status: investigating
trigger: "Phase 55 deferred findings: (1) pools=off with 16 MiB chunks slower than before R1; (2) macOS daemon memory of one cold read grows with file size; (3) macOS slot hits only about half"
created: 2026-12-16T00:00:00Z
updated: 2026-12-16T00:00:00Z
---

## Current Focus

hypothesis: (1) Buffers::none() gives Slots::none() (cap 0), so pools=off keeps no decoded chunk and each READ inside a 16 MiB chunk fetches and checks it again; pre-R1 FileReader kept `chunk: Option<(ObjectId, Vec<u8>)>` with pools off too.
test: a counter test, pools off, 16 MiB-class chunk, several READs inside it, count decodes (expect 1, see N)
expecting: decodes == number of READs today (RED); 1 after the fix
next_action: write the RED test in crates/slicefs-cli/tests/read_slot_tests.rs, then change Buffers::none()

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

## Resolution

root_cause:
fix:
verification:
files_changed: []
