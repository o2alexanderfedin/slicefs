# SliceFS IO performance: causes, plan and pools

Date: 2026-12-15. Code: `develop` at `f53bb182` (v2.6.1 plus the v2.6 archive).
Host: Docker (OrbStack) on a Mac, 32 vCPUs, release build with line tables.
One writer (`dd ... conv=fsync`), one reader, files of 256 MiB, page cache
dropped before each step. Raw data, scripts, `perf` profiles and the full
findings of the five investigators and their critics are in
`research_notes/SliceFS IO performance/`.

## 1. Summary

- SliceFS is **7x to 15x slower than direct disk for new data**, 3x to 5x
  for duplicate data, and 4x to 6x for reads (table in section 2).
- On this host, the daemon is **CPU-bound on one thread**. A new-data write
  costs 12-17 ms of daemon CPU per MiB, which allows at most 60-80 MiB/s.
  Direct fsync writes are fast on this VM (400-850 MiB/s), so the disk is not
  the limit here. On a CI runner with a slower disk, the disk share is larger.
- The CPU goes to three things, in this order. The effects overlap, so they
  do not add up.
  1. **zstd**: a new zstd context for each chunk of about 8 KiB (about 128
     per MiB written and per MiB read), and level 3 compression on the
     request thread.
  2. **New memory for each 1 MiB temporary**: the fixed 128 KiB mmap
     threshold (Phase 21 allocator work) turns each one into a mmap, about
     256 zero-filled page faults and a munmap.
  3. **The write log holds the full data**: about 9-10 copies of each byte,
     and a second copy of each byte on disk. This is the largest cost for
     duplicate data.
- **Measured fix 1:** reuse of one zstd context per thread gives new writes
  +27% to +80%, text reads +25%, and +4 MiB of RSS. No format change.
- **With the fixes that keep the format and crash safety** (zstd context
  reuse plus no mmap churn), new writes reach 79-150 MiB/s. That is still
  4x to 10x from direct disk.
- **mmap and caches:** mmap of pack files was checked and dropped (it saves
  one copy per chunk; the hash and decompress stay, and mapped pages count in
  RSS). The caches that help are `FOPEN_KEEP_CACHE` for the kernel page
  cache, plus reused zstd contexts and buffers in the daemon.
- **The 10-20% goal needs three structural changes**: (a) data written once
  (no data in the write log), (b) the chunk, hash and compress work spread
  over more than one core, off the request thread, and (c) a lighter or
  deferred compression. Change (a) is a one-way door for the owner.

## 2. Measured numbers (clean run)

Median of 5 rounds, with the order of settings rotated in each round; the
range is in brackets. Each step writes a different source file: "new" data
is not in the store yet, "dup" data is. CPU is daemon user plus system time.
Peak RSS is VmHWM of the daemon.

### 2.1 Throughput, MiB/s

| Corpus | Setting | New 128 KiB | New 1 MiB | Dup 128 KiB | Dup 1 MiB | Read 1 MiB | Peak RSS MiB |
|---|---|---|---|---|---|---|---|
| random | **direct disk** | **416** [328-558] | **680** [415-848] | - | - | **1396** | - |
| random | today | 56 [46-58] | 71 [65-78] | 132 [130-150] | 176 [135-184] | 326 [309-330] | 83 |
| random | zstd context reuse | 84 [77-100] | 128 [94-130] | 127 | 180 | 313 | 87 |
| random | context reuse + no mmap churn | 94 [59-109] | 150 [119-156] | 200 | 228 | 325 | 143 |
| random | no zstd + no mmap churn | 130 [94-148] | 163 [115-210] | 185 | 226 | 317 | 137 |
| random | no write log | 72 [56-74] | 88 [84-96] | 223 | 242 | 319 | 82 |
| text | **direct disk** | **388** [354-430] | **851** [669-905] | - | - | **1453** | - |
| text | today | 51 [41-52] | 57 [50-64] | 129 [95-144] | 172 [126-182] | 247 [244-251] | 83 |
| text | zstd context reuse | 65 [58-69] | 75 [70-90] | 125 | 175 | 310 [302-311] | 87 |
| text | context reuse + no mmap churn | 79 [73-83] | 88 [65-100] | 148 | 213 | 310 | 138 |
| text | no zstd + no mmap churn | 138 [137-163] | 218 [212-222] | 188 | 235 | 349 | 133 |
| text | no write log | 57 [48-64] | 69 [60-70] | 209 | 253 | 249 | 83 |

"Random" is `/dev/urandom`. "Text" is a tar of `/usr` (gzip -1 makes it 43%
of its size). "No mmap churn" was measured with the default glibc threshold,
so its RSS is higher. The real fix (reused buffers) should keep today's RSS;
that is not measured yet.

### 2.2 Daemon CPU, ms per MiB

| Corpus | Setting | New 128 KiB | New 1 MiB | Dup 1 MiB | Read 1 MiB |
|---|---|---|---|---|---|
| random | today | 15.1 | 12.2 | 4.8 | 4.1 |
| random | zstd context reuse | 9.5 | 6.7 | 4.8 | 4.2 |
| random | context reuse + no mmap churn | 8.2 | 5.4 | 3.5 | 3.8 |
| random | no zstd + no mmap churn | 4.8 | 4.5 | 3.5 | 3.8 |
| text | today | 17.4 | 15.5 | 4.8 | 6.7 |
| text | zstd context reuse | 13.1 | 11.2 | 5.0 | 5.0 |
| text | context reuse + no mmap churn | 10.8 | 9.6 | 3.6 | 4.9 |
| text | no zstd + no mmap churn | 5.2 | 3.5 | 3.4 | 3.5 |

### 2.3 What the numbers show

- **Throughput follows the CPU per MiB.** For example, text, new 1 MiB:
  15.5 ms/MiB gives 57 MiB/s, and 3.5 ms/MiB gives 218 MiB/s.
- **The zstd context per chunk is the largest single waste.** Context reuse
  cuts 4-6 ms/MiB from new writes, with the same output bytes.
- **zstd level 3 itself is the next cost on data that compresses.** Text,
  new 1 MiB: 9.6 ms/MiB with compression, against 3.5 ms/MiB without it.
  Compression saves disk (text store: 577 against 737 MiB), but it runs on
  the request thread.
- **The mmap churn costs 1-2 ms/MiB.** Reused buffers must give this gain
  without the +50 MiB of RSS.
- **The write log matters most for duplicate data** (dup 1 MiB: 176 → 242
  random, 172 → 253 text). For new data its share is smaller than the share
  of zstd, but after the zstd fixes it is the largest one left.
- **Block size has a smaller effect than new against duplicate data.** New
  writes are 11-60% faster at 1 MiB than at 128 KiB. (The first profile run
  wrote duplicate data at 1 MiB, so its `w-1M` profile is the dedup path.)
- **Reads** are 4-6x slower than direct. A new zstd context per chunk on text
  costs about 25%. In an earlier run, the removal of the hash check on read gave
  +25-30% (566 against 436 MiB/s, random).
- **Noise:** about ±25% between rounds. Differences below about 25% in one
  row are not resolved.

## 3. Five whys

### 3.1 New-data writes: 51-71 MiB/s against 390-850 MiB/s direct

1. Why slow? Each `write()` request finishes all its work before the reply,
   and `dd` has one request in flight.
2. Why so much work per request? The request thread runs FastCDC, BLAKE3,
   zstd and the pack append for each chunk (`chunk-store/src/file.rs:202-213`,
   `storage-engine/src/writer.rs:959-980`). It also encodes the full payload
   into the write log and writes it before the reply
   (`slicefs/src/filesystem.rs:3504`, `slicefs/src/handlers.rs:506-507`).
3. Why does this cost 12-17 ms/MiB? Per MiB it builds about 128 zstd contexts
   (`storage-engine/src/pack.rs:149`, `zstd::bulk::compress`), compresses at
   level 3, makes about 9-10 copies of the data, and does about 5 allocations
   of 1 MiB or more.
4. Why are those allocations expensive? `mallopt(M_MMAP_THRESHOLD, 128 KiB)`
   (`slicefs/src/alloc_tune.rs:29-35`) sends each one to mmap: about 1,280
   page faults per MiB, plus a munmap for each.
5. Root cause: the write path is a synchronous chain on one thread, and it
   makes new temporary objects (zstd contexts, 1 MiB buffers, encoded log
   records) for each chunk or request. It does not reuse them.

### 3.2 Each byte goes to disk twice

1. Why? The per-op write log stores the full payload of each `write()`
   (`slicefs/src/oplog.rs:157`), and the pack stores it again.
2. Why the data and not a reference? Replay needs the bytes, and a chunk in
   the open pack is not on disk until the pack is sealed (32 MiB) or the
   30 s commit runs.
3. Why not seal earlier? Packs are write-once whole files
   (`storage/src/shared_dir.rs:308-341`), and the S3 backend cannot append.
   A seal for each fsync would make many small packs.
4. Why must the log hold each write? The per-op contract
   (`metadata/src/wal/per_op.rs:1-5`): a write that the daemon acknowledged
   survives a daemon crash.
5. Root cause: durability is designed as "log now, pack later". There is no
   durable append path that writes the data only once.

### 3.3 Reads: 250-330 MiB/s against about 1400 MiB/s direct

1. Why slow? Each FUSE read fetches its chunks one at a time
   (`chunk-store/src/file.rs:471-472`). The batched reader path in the
   engine (`get_many`, which joins adjacent reads) is not used.
2. Why is each fetch expensive? An index lookup under the writer state mutex
   (`storage-engine/src/writer.rs:267-270`), a pread, a copy or a decompress
   with a new zstd context, and a BLAKE3 check of the whole chunk
   (`storage-engine/src/pack.rs:170-179`).
3. Why new buffers each time? The read API returns an owned `Vec`; with the
   128 KiB threshold, each large reply buffer is a new mmap.
4. Why is the kernel page cache not reused? Live mounts open files without
   `FOPEN_KEEP_CACHE` (`slicefs/src/filesystem.rs:1893-1901`), so each open
   drops the cache, also right after a write.
5. Root cause: the read API works per object and makes new objects each
   time. The hash check on every read is a design choice for packs that are
   not trusted.

## 4. Stalls found in the code, not measured yet

These hurt more with more writers or long runs.

- **The pack seal runs on the request thread.** When a 32 MiB pack is full,
  the `write()` that filled it hashes all 32 MiB again, writes it, fsyncs the
  file, renames it and fsyncs the directory, under a mutex for the whole
  process (`storage-engine/src/writer.rs:1271`,
  `storage/src/shared_dir.rs:310-341`).
- **The write log is trimmed with a full re-read.** At each commit,
  `drop_before` (`storage/src/journal.rs:258-296`) reads back every record and
  checks its CRC, copies the tail to a new file and syncs it, all under the
  journal mutex. Each write that logs meanwhile waits. Because the log holds
  full data, this grows with the bytes written since the last commit.
- **The journal mutex is held across `fdatasync`**
  (`storage/src/journal.rs:229-236`): the fsync of one writer blocks the log
  writes of all others.
- **Commits do not count write-log bytes** (`metadata/src/store.rs:595-604`):
  a long write through one open file can grow the log, and the replay after a
  crash, to the size of the file.
- **Reads of a file open for streaming writes store new objects**
  (`slicefs/src/filesystem.rs:4128-4130`, `chunk-store/src/file.rs:363-386`).
  These objects are garbage, so repeated reads (for example `tail -f`) grow
  the store.

## 5. Ideas checked and dropped

| Idea | Why it was dropped |
|---|---|
| Raise `max_write` or `max_pages` | fuser asks for 16 MiB; the kernel caps it at 1 MiB, so it is 1 MiB today |
| Raise readahead in FUSE init | init can only lower it; the limit is the `read_ahead_kb` sysfs setting |
| One `pwritev` for a batch of log records | saves 1 syscall per 1 MiB write |
| Fewer locks per chunk | about 600 locks per MiB without contention cost tens of µs |
| Raise the mmap threshold | +50 MiB RSS; reused buffers give the same gain |
| "Sync the write log at fsync only" | measured: no gain; the cost is the encode step and the copies, not the sync |
| FUSE writeback cache now | about 0-10% for `dd`; breaks the per-op crash promise; out-of-order writes fall to the overlay |
| Bloom filter for the dedup index | the per-chunk cost is local work, not index IO; conflicts with "no whole map in RAM" |
| FUSE passthrough / splice now | needs a plain copy of the file outside the store; doubles disk use |
| Skip the hash check after the first read | needs a set of all checked ids: unbounded memory |
| mmap of pack files for reads | saves 1 copy per chunk, but the per-chunk hash and decompress stay; batched reads give most of the gain; mapped pages count in RSS |

## 6. Plan

### 6.1 Tier 1: no format change, same crash safety

| # | Change | Expected effect | Memory |
|---|---|---|---|
| 1 | One reused zstd compressor and decompressor per thread | **measured**: new writes +27% to +80%, text reads +25% | +4 MiB measured |
| 2 | Reused buffers for the 1 MiB temporaries: encode the log record once, pass the pool payload by ownership, reuse reply buffers per worker | about the "no mmap churn" gain (+10-25% on top of #1) | bounded: 1-2 buffers per worker |
| 3 | zstd level 1 by default; skip zstd for a stream after N chunks that do not compress; #634 `--compression none` stores raw | **measured** (level 1 with #1): text new 128 KiB 65 → 83 MiB/s, no clear gain at 1 MiB; random data gains only from the skip | none |
| 4 | Pack seal on a background thread with `seals_in_flight = 1` | removes 2 stalls per 64 MiB from `write()` | up to +32 MiB; must be measured |
| 5 | `drop_before` with an LSN-to-offset map, or a new log file at the cut; no `fdatasync` under the state mutex | removes a stall that grows with data since the last commit | small |
| 6 | Commit trigger on write-log bytes (after #5) | bounds log size and replay time | none |
| 7 | Reads: one `get_many` per request (limit: request size plus one chunk); no index lookup under the writer mutex | fewer preads, copies and lock waits | bounded by the request |
| 8 | Reads: `FOPEN_KEEP_CACHE` with explicit invalidation on live mounts | re-reads and read-after-write at page-cache speed | kernel page cache only |
| 9 | Reads of a file open for streaming writes store no objects | stops store growth on reads | none |

Expected result of Tier 1, from the measured "context reuse + level 1 + no
mmap churn" row (section 6.4): new writes about 90-165 MiB/s, dup writes
about 190-235 MiB/s, reads about 310-330 MiB/s, at about today's RSS (if the
buffer reuse keeps RSS as planned). That is still 3x to 8x from direct disk
for writes and about 4x for reads. On text, compression at level 1 still
costs about 4-5 ms per MiB on the request thread.

### 6.2 Tier 2: larger changes

Item 1 and item 5 are one-way doors for the owner. Items 2 to 4 are
reversible policy choices. Item 3 is a new idea from this report; no critic
checked it.

1. **Write the data once.** Log a reference to the chunks, not the bytes.
   Measured upper bound with the log off: dup writes +40-50%; with Tier 1, the
   log is the largest cost left. Costs:
   - a new log record type, so a read path or conversion is needed (#156);
   - chunks must be durable at fsync time: a stage area or an early seal;
   - a weaker per-op promise: a write that the daemon acknowledged but that
     was never fsynced can be lost in a daemon crash, unless each write
     spills its raw data;
   - GC must keep the chunks that the log references.
2. **Parallel chunk pipeline.** Move FastCDC, BLAKE3 and zstd off the request
   thread to a bounded queue served by several cores, in order per file.
   After Tier 1, one core still needs about 5-9 ms/MiB for new data, so it
   stops at about 110-200 MiB/s; direct disk is 360-850 MiB/s here. Write
   errors then show at fsync or close, not at `write()`: a change that POSIX programs can see.
3. **Compression off the critical path.** Store chunks raw at write time and
   compress them during pack seal or GC, on a background thread. This keeps
   the disk space gain without the 6 ms/MiB on the request thread.
4. **Hash check on read** as a store setting: "always" (today), or "at ingest
   and scrub" for trusted local stores. +25-30% on reads.
5. **FUSE writeback cache (Linux)**, only with item 1 or 2, because it also
   changes the per-op promise.

### 6.3 The budget for 10-20% overhead (a design estimate, not measured)

- Direct disk here costs about 1.2-1.5 ms per MiB at 1 MiB blocks. An
  overhead of 10-20% leaves 0.12-0.3 ms per MiB for SliceFS (0.24-0.5 ms at
  128 KiB).
- The lowest daemon CPU measured is 3.3-3.5 ms per MiB (duplicate data, no
  write log). The FUSE floor costs only 0.2 ms per MiB, so the 3.3 ms is
  FastCDC, BLAKE3, the index and the copies.
- So more than 90% of the work must leave the wall-clock path of the writer:
  spread over other cores (Tier 2 item 2), deferred (item 3), or removed
  (item 1). A program that calls `fsync` still waits for the deferred work,
  so the extra cores must keep up with the disk.
- The FUSE floor (a `write()` that replies at once) is about 1200 MiB/s
  (section 6.4). So the FUSE transport leaves room for the goal: the gap is
  all in SliceFS's own work.

For reads, the path is Tier 1 #7 and #8 plus Tier 2 item 4. Re-reads with
`FOPEN_KEEP_CACHE` come from the page cache and have no daemon cost.

### 6.4 Last experiment: zstd level 1 and the FUSE floor

Median of 3 rounds, MiB/s (daemon CPU ms/MiB in brackets).

| Corpus | Setting | New 128 KiB | New 1 MiB | Dup 1 MiB | Read 1 MiB | Peak RSS MiB |
|---|---|---|---|---|---|---|
| random | direct disk | 412 | 848 | - | 1461 | - |
| random | context reuse, level 3 | 90 (9.0) | 93 (8.6) | 182 | 319 | 86 |
| random | context reuse, level 1 | 99 (8.0) | 137 (6.1) | 182 | 321 | 84 |
| random | context reuse, level 1, no mmap churn | 108 (7.0) | 164 (4.8) | 236 | 331 | 126 |
| random | **FUSE floor** (reply at once, no work) | **1221 (0.2)** | **1240 (0.2)** | - | - | 9 |
| text | direct disk | 361 | 736 | - | 1440 | - |
| text | context reuse, level 3 | 65 (13.0) | 92 (9.8) | 122 | 302 | 87 |
| text | context reuse, level 1 | 83 (10.2) | 84 (10.4) | 177 | 313 | 85 |
| text | context reuse, level 1, no mmap churn | 90 (9.2) | 120 (7.3) | 233 | 310 | 134 |
| text | **FUSE floor** | **1198 (0.2)** | **1244 (0.2)** | - | - | 9 |

- The FUSE floor is faster than direct disk with fsync, because it writes
  nothing. It shows that the kernel FUSE path costs less than 1 ms per MiB of
  wall time here.
- Level 1 is a small gain (0-25%). Compression stays a large cost on text, so
  Tier 2 item 3 (compression off the request thread) is the larger lever.

### 6.5 Later

- FUSE over io_uring (Linux 6.14+): needs a fuser patch; mostly helps
  metadata latency.
- One `clone_fd` channel per worker: helps small requests; must keep the
  byte weights of the pool and the drain at shutdown.

## 7. Limits of this study

- One host: an OrbStack VM on a Mac with a fast disk. CI runners have
  4 vCPUs and a slower disk, so there the disk share is larger.
- One writer only. The stalls in section 4 are not measured.
- The small-file and metadata paths were read in code only.
- The experiment switches (`XP_NOZ`, `XP_CTX`, `XP_NOMALLOPT`, `XP_NOVERIFY`,
  `XP_NULLWRITE`)
  were a patch in a copy of the tree inside the container. They are not in
  the repo.
- #519 (pool bench write regression since Phase 21) is still open. The same
  matrix on `7853542` would show what caused it.

## 8. Second pass: owner direction and the combined architecture

### 8.1 Owner direction (2026-12-15)

- Reads are the top priority: as close to direct disk access as possible.
- Writes: as few moves of the data from one buffer or storage to another as
  possible before it reaches its final place. The crash promise stays: a
  `write()` that the daemon acknowledged survives a daemon crash. Section 6.2
  item 1 ("log a reference and accept a weaker promise") is therefore
  withdrawn. The goal is fewer hops, not fewer guarantees.
- Metadata: handle it in a smarter way.
- A functional approach with effects might help.

### 8.2 Read floors (measured, 3 rounds, 256 MiB, MiB/s)

| Read | Random | Text | Daemon CPU ms/MiB |
|---|---|---|---|
| Direct disk, cold (this run) | 2990 | 3197 | - |
| Direct disk, warm | 6964 | 7017 | - |
| FUSE floor (read replies with no work) | 2562 | 2433 | 0.3-0.4 |
| Today, cold, 1 MiB | 431 | 251 | 3.1-6.0 |
| zstd context reuse, cold | 616 | 355 | 2.2-4.0 |
| Today, warm re-read | 663 | 250 | 2.1-6.1 |
| `FOPEN_KEEP_CACHE`, warm re-read | 5041 | 5524 | 0.0 |

- The FUSE read path allows about 80% of direct disk. The gap is daemon CPU:
  2-6 ms/MiB against a floor of 0.3-0.4.
- Warm reads reach 75-80% of direct with `FOPEN_KEEP_CACHE` alone. Today every
  open drops the page cache.
- Target for cold reads: about 0.5-1.0 ms/MiB of daemon CPU.

**Syscalls and copies per MiB of a cold read (measured, 256 MiB, Linux in
Docker)**

A syscall is a system call. The numbers come from `strace -f -c`, attached to
all threads of a new daemon.
The page cache is dropped first. Then `dd bs=1M` reads a file of 256 MiB.
There is one run per row. The script is
`research_notes/SliceFS IO performance/strace-read.sh`, and it runs only
through `scripts/docker-linux-test/run.sh cold-read`. The raw output is in
`research_notes/SliceFS IO performance/read-plan-strace-raw.txt`. "Before" is
commit `d695abdf`: the read path with one fetch per chunk. Plans 54-01 and
54-02 are in that commit, but its read path does not use them. "After" is the
read plan of plans 54-03 to 54-06, at commit `e76593ed`.

| Code | Data | Syscalls | `pread64` | `writev` | `read` | `futex` | Other | Copies |
|---|---|---|---|---|---|---|---|---|
| Before | Random | 202.7 | 118.3 | 8.0 | 14.2 | 29.8 | 32.4 | 5 |
| Before | Text | 192.3 | 114.6 | 8.0 | 14.3 | 30.7 | 24.7 | 5 |
| After | Random | 73.8 | 16.4 | 8.0 | 13.4 | 27.3 | 8.7 | 3.14 |
| After | Text | 72.9 | 16.9 | 8.0 | 13.5 | 27.2 | 7.3 | 4.14 |

All values are per MiB of the file. "Other" is every syscall that the table
does not name.

How the copies are counted:
- Kernel copies, 3 after: the `pread` into the extent buffer, the reply
  `writev` into the kernel, and the copy to the process that reads.
- User-space copies after: the `READ COUNTERS` lines of
  `cargo test -p chunk-store --test read_plan` (plan 54-04). That test reads 4
  MiB files with 128 KiB READs (FUSE read requests) from a MemShared store in
  memory. It is not the Docker run. The decoded bytes, the slot bytes and the
  bytes copied from the slot are each divided by the bytes read. Random: (0 +
  103059 + 41381) / 1048576 = 0.14. Text: (1048576 + 90857 + 58116) / 1048576
  = 1.14.
- Before, 5 (section 8.3 item 1; counted from the code, not measured): the
  `pread` of each chunk, the copy of the check (`to_vec`, or the decompression
  into a new `Vec`), the copy into the reply `Vec`, the reply `writev`, and
  the copy to the process that reads.

Result against the target (about 24-32 syscalls and 3-4 copies per MiB; about
160 and 5 before):
- Random: 73.8 syscalls per MiB, so the syscall target is not met. 3.14 copies
  per MiB, so the copy target is met.
- Text: 72.9 syscalls per MiB, so the syscall target is not met. 4.14 copies
  per MiB, so the copy target is not met: it is 0.14 above 4. The decode of
  each byte counts as one copy.
- The before rows have 192.3-202.7 syscalls per MiB. This is more than the
  estimate of about 160 in section 8.3.
- The read plan cut `pread64` from 114.6-118.3 to 16.4-16.9 per MiB. This is
  about 2 for each READ of 128 KiB. The plan allows 1-2 extents for each pack.
  The test of plan 54-04 on MemShared shows 1. The cause of the second
  `pread64` was not measured. "Other" fell from 24.7-32.4 to 7.3-8.7 (fewer
  `statx`, `mmap`, `munmap` and `madvise` calls).
- `pread64` + `read` + `writev` is 37.8 per MiB (random) and 38.4 per MiB
  (text). These three counts alone miss the target of 24-32.
- The read plan does not change the rest. `futex` (about 27 per MiB) and
  `poll` (about 5.4 per MiB) are the waits and wake-ups of the daemon threads.
  About 5.4 `read` calls per MiB fail, beside the 8 per MiB that get a
  request. One request and one reply on `/dev/fuse` for each READ is 16 per
  MiB.
- The host was busy with other builds during the runs. The `pread64`, `read`
  and `writev` counts do not depend on the load. The `futex` and `poll` counts
  can change from run to run, and each row is one run. This table gives no
  time. Phase 55 measures the daemon CPU per MiB.

### 8.2a Where a cold read spends its CPU (measured)

`perf` of a cold read of 256 MiB of random data, zstd context reuse on,
shares of daemon CPU (children counted):

| Item | Share | Note |
|---|---|---|
| `pread` of pack bytes (kernel copy to user and readahead) | 31% | one pread per 8 KiB chunk; direct `dd` pays the copy too, but once per 1 MiB |
| BLAKE3 check of each chunk | 9.5% | the hash check on read |
| `load_node` (manifest tree nodes, with decompress) | 8.8% | tree walk from the root for each chunk |
| FUSE reply copy | 7.7% | the copy into `/dev/fuse` |
| TLB flush IPIs (`smp_call_function_many_cond`) | 7.4% | from munmap of short-lived mmap buffers |
| `check` inside the `retain` of `read_pack` | 7.2% | the per-object check (copy, hash) of `reader.rs:590-597`; overlaps the BLAKE3 row |
| zstd decompress (nodes) | 4% | |
| `from_buffer` (look in the open pack) | 3.8% | |

Facts from the trace run:
- **Every FUSE READ is 128 KiB** (2048 READs for 256 MiB). `read_ahead_kb`
  is 128, and the daemon cannot raise it from FUSE init. So each READ covers
  about 16 chunks, and each per-READ cost is paid 8 times per MiB.
- **At most 2 READs are in flight** (`queue_max=2`).
- New item for the read plan (8.3): the per-chunk node walk goes away with
  a leaf cursor. The TLB flushes go away with reused buffers.

### 8.2b Cold reads after R1 (measured)

R1 is the read work of Phases 54 and 55. It has one read plan for each FUSE
READ (one read request from the kernel), pooled buffers, the hash check and
the decompression in place, the iovec reply (one reply from a list of
buffers, with no copy into one buffer) and the decoded-chunk slot (memory
that keeps a checked chunk for the next READs). This section gives the cold
reads after R1.

The machine was not quiet, because other builds ran on the host. For this
reason, each SliceFS read has a direct read of the same file immediately
before it, on the same machine at the same time. Compare each SliceFS number
with the direct read in its row. Compare two versions of the code on the
SliceFS columns. The load is recorded only as information.

**Linux, default chunk profile (4/8/32 KiB)**

"After R1" is commit `de6c70d0`. "Before" is commit `d695abdf`, the read path
with one fetch per chunk (the same "before" as the syscall table of 8.2). The
code is the same up to commit `7437bf9c`. The run was on 2026-12-16, in
Docker (OrbStack) on the Mac, with 32 vCPUs (virtual CPUs), 3 rounds and
files of 256 MiB. The rows of the two versions ran alternately in one
container, so both versions had the same load. The 1-minute load average of
the Docker VM (virtual machine) was 0.60-2.56 on the rows. The 1-minute load
average of the macOS host was 8.74-19.82.

Median of 3 rounds. The range is in brackets. Daemon CPU is in ms/MiB.

| Corpus | `pools` | Code | Direct MiB/s | Writer mount MiB/s | Writer mount ms/MiB | Read-only mount MiB/s | Read-only mount ms/MiB | Peak RSS MiB | Time x |
|---|---|---|---|---|---|---|---|---|---|
| random | `true` | after R1 | 3200 [1333-3325] | 499 [497-521] | 2.5 | 590 [238-674] | 2.3 [2.0-6.4] | 13 | 4.8 [2.3-14.0] |
| random | `true` | before | 3325 [3282-3368] | 464 [334-475] | 3.0 [3.0-3.9] | 594 [590-615] | 2.4 [2.3-2.4] | 14 [14-15] | 5.6 [5.3-5.7] |
| random | `false` | after R1 | 1610 [945-3325] | 481 [337-482] | 3.1 [3.0-4.8] | 583 [357-590] | 2.5 [2.4-4.7] | 13 [13-14] | 2.8 [2.7-5.6] |
| random | `false` | before | 3241 [3241-3325] | 463 [445-471] | 3.2 [3.1-3.3] | 557 [557-578] | 2.6 [2.6-2.7] | 13 [12-14] | 5.8 |
| text | `true` | after R1 | 3241 [793-3325] | 418 [396-424] | 3.8 [3.6-3.9] | 456 [310-456] | 3.5 [3.4-5.2] | 13 [12-13] | 7.1 [2.6-7.3] |
| text | `true` | before | 3122 [1000-3413] | 390 [373-397] | 4.2 [4.0-4.3] | 399 [296-414] | 4.2 [4.0-5.7] | 14 | 7.8 [3.4-8.3] |
| text | `false` | after R1 | 3200 [3122-3282] | 289 [288-294] | 6.0 [5.9-6.1] | 303 [303-308] | 5.7 | 14 [13-15] | 10.4 [10.3-10.9] |
| text | `false` | before | 3241 [1347-3282] | 291 [280-295] | 6.0 [5.9-6.2] | 306 [206-311] | 5.8 [5.7-8.9] | 14 | 10.4 [4.4-15.9] |

Method:
- Each row uses a new store. A writable mount writes the file
  (`dd ... conv=fsync`) and then a filler file of 64 MiB. Because of the
  filler, the open pack does not hold the end of the measured file.
- Each read drops the page cache first, then reads with `dd bs=1M`. The order
  in each row is: a direct read, the read on the writer mount, a direct read
  again, and the read on a new mount with `--read-only --follow-interval 0`.
  The new mount only reads.
- "Direct" is the direct read immediately before the read-only read. It reads the
  same source file on the plain file system of the container. "Time x" is the
  time of the read-only read divided by the time of that direct read (the
  median of the ratios of the rows).
- The writer mount uses the method of the earlier rows (`ab.sh`): its daemon
  also wrote the file. Its CPU compares with the earlier rows and with the
  target.
- The read-only mount gives a second read and the peak RSS (resident set
  size: the memory of the daemon in RAM). The peak RSS is VmHWM (the peak RSS
  that Linux records), read after the read and a `cmp`. This RSS has no write
  part. For this reason, it does not compare with the peak RSS of the earlier
  rows.
- CPU is the user time plus the system time of the daemon from
  `/proc/<pid>/stat`, in steps of 10 ms.
- `cmp` compared the bytes of each SliceFS read with the source. All 48 rows
  of the run match.
- The direct reads go from 480 to 3507 MiB/s, and most of them are near 1300
  or near 3200 MiB/s. The cause is not known. For this reason, the "Time x"
  ratios are correct only to about 2.5x.
- Raw rows: `research_notes/SliceFS IO performance/cold-read-linux-raw.txt`.
  Script: `cold-read.sh` in the same folder. The script runs only through
  `scripts/docker-linux-test/run.sh cold-read`.

Comparison with the earlier rows:
- 8.2 "Today, cold, 1 MiB": 431 MiB/s (random) and 251 MiB/s (text), at
  3.1-6.0 ms/MiB. 9.7 slice 1 "cold read 1 MiB" with `pools = true`: random
  316 MiB/s at 4.2 ms/MiB, text 305 MiB/s at 5.0 ms/MiB. The writer mount now:
  random 499 MiB/s at 2.5 ms/MiB, text 418 MiB/s at 3.8 ms/MiB.
- The earlier rows come from other runs at other commits. The direct reads of
  those runs were also different. The "before" rows of this run are the base
  for a correct comparison.
- After R1 against before, with the default profile:
  - Writer mount, `pools = true`: 2.5 against 3.0 ms/MiB (random) and 3.8
    against 4.2 ms/MiB (text). The CPU is 0.4-0.5 ms/MiB lower in each round,
    and the ranges do not overlap.
  - Read-only mount, `pools = true`: 2.3 against 2.4 ms/MiB (random), which is
    equal. Text: 3.5 against 4.2 ms/MiB, but the ranges overlap.
  - With `pools = false`, the CPU of the two versions is equal.
  - The MiB/s differences are smaller than the noise between rounds (about
    ±25%, section 2.3).
- The estimate of 8.3 (600-850 MiB/s on Linux without the readahead change)
  is not met: the read-only mount reads 590 MiB/s (random) and 456 MiB/s
  (text).
- Peak RSS: 13-14 MiB on the read-only mount. The earlier 82-84 MiB is the
  peak RSS of a mount that also wrote the file. For this reason, the two
  numbers do not measure the same memory.

Target (about 0.5-1.0 ms/MiB of daemon CPU, 8.2), after R1, `pools = true`:
- Random: the writer mount uses 2.5 ms/MiB and the read-only mount uses
  2.3 ms/MiB. The target is not met.
- Text: the writer mount uses 3.8 ms/MiB and the read-only mount uses
  3.5 ms/MiB. The target is not met.
- The 16 MiB rows below also do not meet the target (2.4 and 4.2 ms/MiB on
  the read-only mount).

**Evidence that the slot works (Linux, 16 MiB chunks)**

The default profile does not use the slot, because its chunks are smaller
than a READ of 128 KiB. The slot is used only with large chunks. These rows
use `--chunk-profile 1024/4096/16384` (minimum, average and maximum chunk
size in KiB). They show that the slot works. They are not a recommended
profile. They come from the same run with the same method (read-only mount
only).

| Corpus | `pools` | Code | Direct MiB/s | Read-only mount MiB/s | Read-only mount ms/MiB | Peak RSS MiB | Slot hits / misses |
|---|---|---|---|---|---|---|---|
| random | `true` | after R1 | 3325 [3161-3413] | 537 [458-551] | 2.4 [2.4-3.0] | 36 | 3983-3986 / 229-232 |
| random | `true` | before | 3012 [2977-3325] | 71 [59-73] | 15.8 [15.4-19.3] | 66 [63-66] | - |
| random | `false` | after R1 (a) | 1185 [952-1455] | 65 [63-66] | 28.4 [28.2-29.5] | 37 [33-38] | 0 / 4215 |
| random | `false` | before | 3241 [3200-3368] | 65 [53-71] | 17.7 [15.8-21.7] | 63 [60-65] | - |
| text | `true` | after R1 | 3241 [3012-3282] | 376 [374-378] | 4.2 [4.2-4.3] | 54 | 3997 / 202 |
| text | `true` | before | 2032 [834-3048] | 34 [28-36] | 31.3 [30.1-38.5] | 55 [54-55] | - |
| text | `false` | after R1 (a) | 1488 [1407-1742] | 20 [20-22] | 96.1 [86.6-98.4] | 54 [53-54] | 0 / 4199 |
| text | `false` | before | 3241 [2327-3507] | 34 [32-36] | 31.2 [29.9-34.0] | 55 [55-58] | - |

(a) Measured before the fix of plan 55-07. At the measured commit,
`pools = false` also switched off the slot, so each READ of 128 KiB fetched
and checked a full chunk. The fix keeps the slot on with `pools = false`.
These two rows do not show the current behavior.

- The slot counters come from the `pools:` line of the read-only mount at
  unmount. They include the `dd` read and the `cmp`, so two reads of 256 MiB.
  The slot evicted no chunk.
- With the slot, about 95% of the lookups hit: 3983-3997 hits for 202-232
  misses. A miss is one fetch of a chunk. At the measured commit, two READs
  in flight that miss the same new chunk both fetch it, because no READ waits
  for another READ. For this reason, the misses can be more than the number
  of large chunks.
- The tests of plan 55-02 count the decodes directly. 128 READs of 128 KiB in
  one 16 MiB chunk decode the chunk 1 time with the slot, and 128 times
  without the slot.
- After R1 against before, with `pools = true`: 537 against 71 MiB/s (random)
  and 376 against 34 MiB/s (text), at 2.4 against 15.8 ms/MiB and 4.2
  against 31.3 ms/MiB. This is the gain of all of R1, not of the slot only:
  the code before R1 also kept the last chunk of each reader.

**First macOS baseline (FSKit)**

The code is commit `acc4e522` (the same code as `7437bf9c`), a release build.
The run was on 2026-12-16, on the Mac host, with macOS 26.2, 32 CPUs, FUSE-T
1.2.9 with the FSKit backend (the file system framework of macOS), 3 rounds
and files of 256 MiB. The 1-minute load average of the host was 14.02-18.10
on the rows. Each SliceFS read has a direct read of the same file immediately
before it.

Median of 3 rounds. The range is in brackets. Default chunk profile
(4/8/32 KiB).

| Corpus | `pools` | Direct MiB/s | SliceFS MiB/s | Daemon ms/MiB | Peak footprint MiB | Max RSS MiB | Time x |
|---|---|---|---|---|---|---|---|
| random | `true` | 4767 [4663-4858] | 938 [921-1069] | 1.4 [1.3-1.4] | 60 [55-61] | 69 [68-70] | 5.1 [4.5-5.2] |
| random | `false` | 5300 [5225-5401] | 991 [899-1032] | 1.4 [1.4-1.6] | 56 [55-62] | 75 [71-82] | 5.3 [5.1-6.0] |
| text | `true` | 5069 [4507-5203] | 844 [769-881] | 3.1 [3.0-3.3] | 63 [61-67] | 101 [100-107] | 5.9 [5.3-6.6] |
| text | `false` | 5079 [4876-5553] | 911 [792-918] | 3.1 [3.0-3.3] | 41 [41-43] | 104 [103-113] | 6.1 [5.4-6.4] |

Method:
- Cold means a new FSKit mount for each read. The run did not use `purge`,
  because it needs a password. For this reason, the source file and the pack
  files can be in the macOS file cache, and the disk part of the read is not
  cold. The ratio gives the cost of the SliceFS path over the same cached
  bytes.
- "Direct" is the same `dd bs=1m` read of the source file on APFS (the
  macOS file system), immediately before the SliceFS read.
- Daemon CPU: `ps -o cputime` of the daemon before and after the read, in
  steps of 10 ms.
- Memory: "maximum resident set size" and "peak memory footprint" of
  `/usr/bin/time -l` over the read-only mount, which only reads. The maximum
  RSS also counts pages that the allocator freed with `MADV_FREE` and that the
  kernel did not take back yet. For this reason, the peak footprint (the
  physical memory that macOS counts for the process) is nearer to the memory
  in use.
- Text corpus: a tar of `/usr/share /usr/lib /usr/libexec` plus `/usr/bin/*`.
  It is not the Linux text corpus.
- These rows are a first baseline. Do not compare them with the Linux rows:
  the host, the FUSE layer and the text corpus are different, and the run did
  not use `purge`.
- Raw rows: `research_notes/SliceFS IO performance/cold-read-macos-raw.txt`
  (with its METHOD line). Script: `cold-read-macos.sh` in the same folder.

Target, `pools = true`: random uses 1.4 ms/MiB and text uses 3.1 ms/MiB. The
target is not met.

**macOS with 16 MiB chunks, before the fixes of plan 55-07** (measured at
commit `7437bf9c`)

Same run and method, `--chunk-profile 1024/4096/16384`.

| Corpus | `pools` | Direct MiB/s | SliceFS MiB/s | Daemon ms/MiB | Peak footprint MiB | Max RSS MiB | Slot hits / misses |
|---|---|---|---|---|---|---|---|
| random | `true` | 5079 [4858-5278] | 646 [561-667] | 4.5 [4.4-5.2] | 211 [192-215] | 543 [538-584] | 137-150 / 150-163 |
| random | `false` (a) | 5172 [5069-5494] | 478 [469-486] | 7.3 [7.3-7.4] | 181 [178-187] | 578 [552-580] | 0 / 300 |
| text | `true` | 5378 [5311-5412] | 408 [369-419] | 8.2 [8.0-9.1] | 216 [212-226] | 584 [552-603] | 143-151 / 147-155 |
| text | `false` (a) | 4732 [4190-5030] | 227 [222-236] | 16.3 [15.7-16.4] | 242 [240-259] | 622 [595-681] | 0 / 298 |

(a) Measured before the fix of plan 55-07, as in the Linux table.

At commit `7437bf9c`, two limits were found:

- **The memory grew with the file size.** One round, random data,
  `pools = true`: the peak footprint was 83, 180, 212 and 237 MiB for files
  of 64, 256, 512 and 1024 MiB (maximum RSS 259, 543, 707 and 894 MiB).
- **The slot hit only about half of the lookups**: 137-151 hits for 147-163
  misses (Linux: about 95%).

Plan 55-07 fixed both. These are counter and memory checks, not timing rows:

- **Memory.** The macOS allocator kept freed big blocks dirty, so they stayed
  in the footprint of the daemon. Now the `slicefs` binary maps each block
  above 1152 KiB with its own `mmap` and unmaps it at free. The bound for big
  buffers is 196 MiB: the 64 MiB slot cap plus 4 READs in flight of 33 MiB.
- **Hit rate.** macOS sends READs of 1 MiB out of order. A file now keeps its
  last 8 chunks, and READs that miss the same chunk share one fetch.

| File | Code | Peak footprint MiB | Max RSS MiB | Slot hit rate |
|---|---|---|---|---|
| 2 GiB | `7437bf9c` | 276 | 1085 | 39% |
| 2 GiB | after 55-07 | 89 | 93 | 82% |
| 4 GiB | after 55-07 | 99 | 103 | 82% |

Two file sizes do not prove that the memory stays flat for all sizes. The
values stay far below the bound. The `mmap` rule also applies to big blocks
on the write path on macOS. Its effect on write speed was not measured.

### 8.3 Design lanes and what survived the critics

Five rival designers (cold reads, warm reads and metadata, hop-minimal
writes, functional effects, a radical rival) each had a hostile critic.
Full text: `research_notes/SliceFS IO performance/design-lanes.json` and
`design-critiques.md`.

**Reads (no format change, no change to crash rules):**

1. **One plan per FUSE READ.** Collect the chunk ids of the request with a
   leaf cursor, place them in one batch, coalesce them into 1-2 extents per
   pack (the current `read_located` / `read_gap` logic,
   `storage-engine/src/reader.rs:521-578`), clamped to the request plus one
   chunk. Today: about 128 fetches, about 160 syscalls and 5 copies per MiB.
   Design: about 24-32 syscalls and 3-4 copies per MiB.
2. **Reused, non-zeroed buffers; per-thread zstd decompressor; check in place**
   (no `to_vec` in `pack::check`); decompress straight into the reply buffer;
   reply with an iovec. The vendored fuser `ChannelSender::send` already takes
   `&[IoSlice]` (`vendor/fuser/src/channel.rs:144-149`), so `data_iov` is a
   small patch.
3. **Keep a decoded-chunk slot for chunks larger than the request.** Without
   it, stores with 16 MiB chunks decode and hash a whole chunk per request.
4. **Index lookups outside the writer state mutex** (`writer.rs:267-270`): look
   up the in-RAM part under the lock, the file runs outside it. A pack-table
   cache is useful only when gated by hit count: with dedup, a 736 KiB table
   load can serve one 8 KiB chunk.
5. **The cursor is a value computed per request over a shared node cache
   keyed by content id.** Today a busy per-inode reader lock sends concurrent
   READs to a cold private reader (`filesystem.rs:3196-3198`).
6. **`FOPEN_KEEP_CACHE` on writable Linux mounts.** The writable mount holds
   the branch lease, so it is the only writer of its tree; no notifier is
   needed for its own writes. Needs a coherence suite: write then reopen,
   partial-page write, `O_TRUNC`, truncate grow and shrink, rename-over, write
   EIO, mmap write. Follower mounts: keep the cache per open when the root
   of the file did not change.
7. **Digest-to-root cache** for the manifest page that every READ fetches
   today (`filesystem.rs:4149-4156`), invalidated by the same hook as item 6
   at every manifest install.
8. **Readahead:** the request size and the number of READs in flight decide
   the wall-clock speed. The daemon cannot raise readahead from FUSE init;
   `read_ahead_kb` in sysfs needs host root. To measure first.
9. **Hash check on read:** stays "always" unless the owner decides otherwise.
   A "verified once" bitmap or an "ingest only" mode are both a weaker trust
   policy (corruption on disk after the first read is not found), and with
   reused buffers a planner bug could leak bytes of another file. Owner call.

Estimate (critics): cold reads about 600-850 MiB/s on Linux without the
readahead change, about 1000-1250 MiB/s with it (to be measured). macOS
(FUSE-T) gets the daemon-side gains only. Section 8.2b has the measured
Linux rows and a first macOS baseline (FSKit). The macOS baseline does not
compare with the Linux rows.

**Metadata:**

- READDIRPLUS with values from the prolly cursor (today a re-read per entry),
  negative entries on writable and fixed mounts, a TTL setting (1 s today).
- Journal: one `pwritev` per drain, a cut offset so `drop_before` does not
  re-read the log, `fdatasync` outside the state mutex with a synced-offset
  watermark (an EIO must still mark the journal broken).
- Flush records ride along with the next sync (not Release: the kernel does
  not wait for RELEASE).
- First: count FUSE requests per opcode (`ls -l` may send `listxattr` and
  `getxattr` per file).

**Writes with fewer hops, same crash promise (staged):**

| Stage | Change | Hops per byte | Format |
|---|---|---|---|
| W0 | one encode + one `pwritev` of the log record; buffers by ownership from the FUSE buffer (vendored fuser change); reused buffers; per-thread zstd context; raw chunks on the request path, compression later | about 10 → about 4 copies | none |
| W1 | pack seal on a seal thread, `seals_in_flight = 1` | removes the inline 32 MiB write + 2 fsyncs | none |
| W2 | the open pack is a disk file (stage file) appended with `pwrite`, sealed by link, not rewritten | -1 copy; up to -100 MiB RSS | none |
| W3 | compression in background compaction (or during upload for remote stores) | keeps disk savings off the request path | none |
| W4 | data written once: raw bytes go to the stage file, the log record holds offsets and a CRC (new tag) | 2 disk writes → 1; about 2-3 copies | new log record: owner decision and a #156 read path |

Rules that W4 must keep (all from the critics):
- the stage `pwrite` finishes before the record is queued, because another
  thread's drain writes all queued records;
- every journal sync path (fsync, fsyncdir, commit, release) syncs the stage
  files first; on macOS a plain `fsync` of the stage, then one `F_FULLFSYNC`
  of the journal;
- replay needs a `truncate_at(lsn)` for a bad stage record;
- a retry after an unclear publish writes a new file, never rewrites a linked
  inode;
- stage files belong to the branch journal and are deleted only after the
  commit cut, never at lease expiry;
- duplicate writes keep their bytes in the log until a GC pin that survives
  a crash is proven;
- only in-order streaming writes get it at first; the reorder window and the
  overlay keep tag-12 records.

Estimate (critics): W0 brings new writes to about 160-220 MiB/s (already
measured as the "no zstd + no mmap churn" rows); W4 to about 220-280 MiB/s
for one writer. More needs the chunk work on more than one core.

### 8.4 Functional core with effects: verdict

- **Useful in a narrow form.** Effects at the durability boundary (stage
  write, log append, sync, link, reply) with an interpreter that records
  the effects and injects faults, behind the current `Journal`, `SharedPacks` and `Scratch`
  traits. The order rules of W4 become assertions, and a crash simulator
  cuts the effect trace at every prefix (daemon crash: page cache kept; power
  loss: unsynced data lost in any order). This fits `crash_inproc` (#490) and
  the virtual-time tests.
- **Useful for reads as a shape:** the read planner is a pure function from
  (request, immutable node cache, places) to a plan of extents, and one
  executor runs it. This makes batches and concurrent READs safe.
- **Not useful as a rewrite of every handler.** The critics found about 0%
  speed from an effect enum alone; the cell state machine already runs IO as
  unlocked steps (`run_step`, generation fences).

### 8.5 Order of work

1. Measure: the FUSE READ size and in-flight count (`SLICEFS_FUSE_TRACE`), a
   `perf` profile of a cold read, and FUSE request counts per opcode.
2. Reads R1: one batched plan per READ, reused buffers, per-thread
   decompressor, check in place, iovec reply, decoded-chunk slot.
3. Reads R2: `FOPEN_KEEP_CACHE` on writable Linux mounts with the coherence
   suite, and the digest-to-root cache under the same hook.
4. Writes W0 and W1 (no format change).
5. Metadata: the cut offset of the journal and the sync outside the mutex, READDIRPLUS,
   negative entries.
6. Effects at the durability boundary with the crash simulator, then W2 and W3.
7. Owner decisions: W4 (new log record), the trust policy for read hashes,
   readahead at mount.

## 9. Pools: objects, memory and mapped files

### 9.1 Why pools

The profiles show that much of the CPU goes to objects that live for one
chunk or one request, are made, used once and freed:

- a zstd context for each chunk of about 8 KiB, on write and on read;
- a new buffer of 128 KiB or more for each request: with the fixed 128 KiB
  mmap threshold, each one is a mmap, about 256 zero-filled page faults, a
  munmap and a TLB flush on all cores (7.4% of cold-read CPU);
- a new `Vec` for each object that a read checks or decompresses;
- an encode buffer for each log record (up to 4 copies of a 1 MiB payload);
- a `pread` into a new buffer for each 8 KiB chunk, with a mutex and, on a
  cache miss, a scan of up to 64 cached pack files.

A pool keeps such an object after use and gives it to the next user. The
cost of make and free is paid once. Each pool has a hard limit, so peak
memory stays known. Issue #472 (buffer pool) is the start of this work.

### 9.2 General rules for every pool

1. **A hard limit in bytes, and one global budget.** Each pool has a cap.
   The sum of the caps is part of the daemon memory budget, next to the dirty
   budget. A pool at its cap frees the object, it does not grow.
2. **Per-thread first, shared second.** The pool workers are fixed threads
   (`slicefs/src/pool.rs`), so a small per-thread cache (1-2 objects) has no
   lock. Overflow goes to a shared bounded queue.
3. **Return by drop.** A guard type gives the object back when it goes out of
   scope. A panic or an early return cannot leak it.
4. **No data from one file is visible to another.** A reused buffer is either
   fully overwritten before it is read (the length is set from the bytes
   actually read, never past them) or cleared. Tests must cover this (#472).
5. **No zero fill when it is not needed.** A buffer that a `pread` fills is
   not zeroed first (`storage-engine/src/reader.rs:584` zeroes it today).
6. **Trim when idle, with a debounce.** After some seconds with no use, a
   pool shrinks toward a low mark, so an idle mount gives memory back. The
   shrink waits for a continuous idle time and goes step by step, so a short
   gap in a burst of work does not free the objects that the next request
   needs again. Section 9.5a gives the rules.
7. **Counters.** Each pool reports hits, misses, bytes held and bytes at the
   cap in the stats line at unmount, so the gain can be measured.

### 9.3 The pools

| Pool | Objects | Today | Bound (proposal) | Expected effect |
|---|---|---|---|---|
| zstd compress contexts | one `zstd::bulk::Compressor` per thread and level | a new context per chunk (`pack.rs:149`) | 1 per worker, about 0.1-1 MiB each | **measured**: new writes +27% to +80% |
| zstd decompress contexts | one `Decompressor` per thread | a new context per chunk (`pack.rs:176`) | 1 per worker, about 0.1 MiB each | **measured**: cold reads +40-50% |
| Request buffers | FUSE request buffers that a job can own: the payload goes to the worker without `to_vec` (`fuse_callbacks.rs:829`) | one buffer per channel, copied per request with more than 1 worker | workers + 2 buffers of `max_write` + header (about 1 MiB each) | -1 copy and -1 mmap per write request |
| Reply buffers | the reply of a READ (128 KiB today) | a new `Vec` per request and per object | 1-2 per worker of request size + 1 max chunk | removes mmap churn and TLB flushes on reads |
| Extent buffers | the target of a coalesced pack `pread` | `vec![0; len]` per extent | 1 per worker, request size + 1 max chunk, not zeroed | removes zero fill and mmap churn |
| Log record buffers | the encoded record of a write | 3-4 new buffers of the payload size | none: encode once into a pooled buffer, or write head and payload as one `pwritev` | -3 to -4 copies per byte written |
| Pack write buffers | the open pack (32 MiB) | already reused through `fl.spare` (`writer.rs:1381-1384`) | keep; later a disk file (W2) | none now |
| Scratch vectors | located lists, id lists, iovec arrays, node decode buffers | new `Vec` per call | per thread, capacity kept, cleared on reuse | fewer small allocations |
| Decoded chunk slot | the last decoded chunk of a reader | one slot per inode, shared by its readers, only for a chunk larger than the request; 64 MiB for all files; on with both values of `pools` (Phase 55, measured in 8.2b) | keep, as a pool entry when chunks are larger than the request (16 MiB profiles) | avoids decode and hash of a big chunk per request |
| Hasher state | BLAKE3 hasher | made per call | per thread | small (BLAKE3 setup is cheap) |
| Pack file handles | open `File` of a pack | an LRU of 64 (`shared_dir.rs:59, 184-224`) with a mutex per read and a scan of up to 64 files on a miss | keep the LRU; look up without the global mutex (sharded map or read lock); replace the `fstat` scan with an event from GC | about -1 `fstat` per `pread` today |
| Mapped files | see 9.4 | none | see 9.4 | see 9.4 |
| Threads | pool workers, a seal thread, a compute pool for hash and compress | workers only; the seal runs on the request thread | compute threads = cores minus the workers | removes the inline seal stall (W1) |

### 9.4 A pool of memory-mapped files

The idea: keep a bounded set of read-only mappings of files that the daemon
reads often, so that a read of metadata, a chunk or a pack finds a mapping
that is already there, if it was not evicted.

**What fits a mapping well:**

- **Sealed packs.** A sealed pack is write-once and named by the hash of its
  bytes (`storage/src/shared_dir.rs:308-341`). Its content never changes, so a
  mapping of it can never be stale. GC deletes a pack with unlink, never with
  truncate. On Linux and macOS, a mapping of an unlinked file stays valid
  until it is unmapped, so a GC delete cannot cause a `SIGBUS`.
- **Pack tables.** The table at the end of each pack (`pack.rs:226-262`) is
  read and decoded for each use today. From a mapping it can be searched in
  place with no copy and no decode.
- **Index run files.** Today each lookup in a file run does an uncached
  `pread` of an index block, a hash and a decode (`index.rs:408-436`). A
  mapping makes each lookup a memory read. Runs are merged and replaced by
  `settle` (`index.rs:925-931`), so the mapping must hold its own file until
  the last user drops it (the `Arc` of the run). To check: how the `Scratch`
  files of a replaced run are freed (unlink or reuse).
- **Metadata pages and manifest nodes** are objects inside packs, so they
  come from the pack mappings. A hot directory or manifest then costs no
  syscall.

**What does not fit:**

- **The open pack and the write log.** They grow and are written. Writes
  through a mapping need `msync` for durability, and a crash in the middle
  of a page leaves torn data. Writes stay `pwrite`.
- **Remote packs (S3).** There is no local file. A local cache file of
  remote packs could be mapped later.
- **Files that can be truncated while mapped.** A truncate under a mapping
  gives `SIGBUS` on access. Only write-once and rename-replaced files go in
  the pool.

**What a mapping saves on a read:**

- the `pread` syscall and its copy from the page cache into a user buffer
  (31% of cold-read CPU is in `pread` today);
- the extent buffer: the hash check reads the mapping in place, and the
  reply iovec can point into the mapping, so the only copy is the kernel
  copy into `/dev/fuse`;
- the mutex and the file lookup of `pack_file` for each object.

**Costs and how the pool bounds them:**

| Cost | Bound |
|---|---|
| A page fault per 4 KiB on the first touch | `madvise(MADV_SEQUENTIAL)` or `MADV_WILLNEED` on the extent of a request; the kernel maps nearby pages on a fault (fault-around) |
| `munmap` sends a TLB flush to all cores | the pool keeps mappings for a long time; a mapping is unmapped only on eviction, not per request |
| Mapped pages count in RSS (as file-backed, shared pages) | a cap on mapped bytes (for example 256 MiB to 1 GiB of address space, a setting); the daemon reports its anonymous memory and its mapped memory apart; mapped pages are page cache, which the kernel can drop under pressure |
| A disk read error shows as `SIGBUS`, not as an error code | a `SIGBUS` handler that turns a fault in a pool mapping into an IO error for that request, or a `pread` fallback for packs that had an error; to design and test |
| Hash check on every read still runs | it runs on the mapping in place; the trust policy for the check is a separate owner decision |
| 32-bit systems | not supported targets; 64-bit address space is enough for many packs |

**Eviction.** An LRU by bytes. A mapping in use (an `Arc` held by a request
or a cursor) is not unmapped; the pool drops its own reference, and the
mapping goes away when the last user drops it. Eviction also follows the
cache of pack file handles, so a deleted pack is closed and unmapped together.

**Platforms.** The pool is daemon-side, so it helps on Linux and on macOS
(FUSE-T and FSKit), unlike kernel features such as passthrough or
`FOPEN_KEEP_CACHE`.

**Relation to the read plan (8.3).** The read plan makes one plan per READ
and coalesces chunks into 1-2 extents per pack. With the mmap pool, an
extent is a slice of a mapping, not a `pread` into a buffer. The plan stays
the same; only the executor changes. So the plan can ship first, with
`pread` and pooled extent buffers, and the mmap executor can follow and be
measured against it.

**Open questions to measure before a decision:**

1. Cold read: `pread` into a pooled buffer against a pooled mapping with
   `MADV_SEQUENTIAL`, CPU per MiB and MiB/s, on Linux and macOS.
2. RSS as the owner sees it: does the mapped (file-backed) memory count
   against the memory limit of the deployment (for example a cgroup limit)?
3. How to handle `SIGBUS` in Rust: a safe handler, or a policy of `pread` for any
   pack with a past error.
4. The effect on the page cache: a mapping and the FUSE page cache of the kernel
   for the same data are two copies in RAM; `FOPEN_KEEP_CACHE` (8.3) keeps the
   second one.

### 9.5 Memory pressure: give memory back when the system asks

A hard cap on each pool keeps the peak known, but a cap is fixed. Both
platforms tell a process when the system is short of memory. The daemon can
use these signals to shrink its pools and mappings at once, and to let them
grow again when the pressure goes away. Today the daemon reads no such
signal (no code in `crates/` reads PSI, cgroup events or the macOS
pressure source).

**Signals:**

| Platform | Signal | Notes |
|---|---|---|
| Linux | PSI triggers: write a threshold such as `some 150000 1000000` to `/proc/pressure/memory`, then `poll()` for `POLLPRI` | per system; the trigger rights for users other than root depend on the kernel version (to check) |
| Linux, in a container | the same trigger on the `memory.pressure` file of the cgroup (cgroup v2), and `memory.events` (counts of `high` and `max` events) | per container: this is the limit that a cgroup charges mapped pages to |
| Linux | `memory.high` of the cgroup, read at start | a soft limit: the daemon can set its own targets below it |
| macOS | `DISPATCH_SOURCE_TYPE_MEMORYPRESSURE` (levels normal, warning, critical) | from libdispatch, or the `kqueue` filter under it; per system |

**What the daemon does at each level:**

| Level | Action |
|---|---|
| Warning (Linux: some stall over the threshold; macOS: warning) | shrink each pool to its low mark; unmap the least recently used mappings down to half of the mmap cap; `madvise(MADV_COLD)` on the rest (Linux) |
| Critical (Linux: full stall, or a `memory.events` `high` event; macOS: critical) | empty the pools except one object per worker; unmap all mappings that no request holds; lower the dirty budget so that dirty data goes to packs sooner; call `malloc_trim(0)` (Linux glibc) |
| Normal again, for some time | let the pools and the mmap cap grow back slowly to their normal caps |

**Rules:**

1. **The signals do not replace the hard caps.** A signal can come late or
   not at all (for example in a container with no access to PSI). The caps
   stay the upper bound; the signals only lower the current target.
2. **One owner of memory.** A small `MemoryGovernor` service in the
   composition root (the `App` of Phase 42.1) holds the global budget, the
   current target of each pool, and the pressure level. Pools ask it before
   they grow. Tests drive it with a fake pressure source and virtual time.
3. **Shrink without a stall.** A shrink frees idle objects and unmaps idle
   mappings only. An object or mapping in use goes away when its last user
   drops it. No request waits for a shrink.
4. **Report what was given back.** Count pressure events per level, bytes
   freed per event, and the time spent at each level, in the stats line at
   unmount.
5. **Count memory in two parts.** Anonymous memory (heap, pools) and mapped
   file pages are reported apart, because a cgroup can charge both, and the
   kernel can drop clean mapped pages without help from the daemon.

**Open questions:**

1. Can a daemon without root rights make a PSI trigger on the kernels that
   SliceFS supports, or must it fall back to a timer that reads
   `/proc/pressure/memory` and `memory.events`?
2. Does FUSE-T or FSKit on macOS limit the daemon in other ways under
   pressure (for example, a kill by the system at the critical level)?
3. The levels and thresholds: what values keep a program that embeds
   SliceFS inside its memory limit without a slow-down in normal use?

### 9.5a Debounce of the shrink

**The problem.** Work comes in bursts: a copy of many files, a build, a
`dd` with gaps between files. A pool that shrinks at each short gap must
make its objects again at the start of the next burst. To make a zstd
context, or a 1 MiB buffer with its mmap, page faults and zero fill, is the
cost that the pool removes. A shrink at each gap brings this cost back, at
the start of each burst.

**The gain of a debounce, by pool:**

| Pool | Idle memory | Gain of a debounce |
|---|---|---|
| zstd contexts (`Codecs`, 9.7 slice 1) | about 1-2 MiB | almost none; an idle shrink is of little use here |
| Buffers (reply, extent, request, log) | tens of MiB | real |
| Mapped files (`PackMaps`, 9.4) | up to hundreds of MiB | real; an unmap and a new map also cost TLB flushes on all cores |

**Rules:**

1. **Keep the recent set of objects in use.** Each pool records the peak of the
   objects in use in a recent window (for example 30 s). An idle shrink goes
   down to that peak, not below it, and never below a floor of one object
   per worker. A pool with the size of the last burst is ready for the next
   one.
2. **Shrink only after a continuous idle time, and in steps.** After T
   seconds with no use (for example 10 s), a pool frees half of the objects
   above its target at each step. A use in the middle starts the idle time
   again.
3. **Grow again slowly after pressure.** When the pressure level goes back
   to normal, the caps go back to their normal values in steps, not at once.
   PSI and the macOS levels can change quickly, and one quiet sample must not
   give all the memory back to the pools.
4. **No debounce for real pressure.** The level critical shrinks at once.
   The level warning can wait about 1 s, so one noisy sample does not cause a
   shrink. The debounce is for the idle shrink only, not for a request of
   the system to give memory back.
5. **One timer for all pools.** The `MemoryGovernor` (9.5) looks at all pools
   at one tick. There is no timer per request, so the hot path has no extra
   cost. The tick uses the injected `Clock`, so tests can drive bursts, gaps
   and pressure in virtual time.

**State per pool (estimate of the cost):** the time of the last use, the
peak in use of the current and the last window, and the current target: a
few atomic counters. The governor reads them at each tick and calls
`Shrink::shrink_to(target)`.

**Settings:** the window, T, the step and the floor are values of `Tuning`,
with the defaults above. The values are to be measured with the burst
benchmark of the slice that adds the `MemoryGovernor`.

### 9.6 Order of work for pools

1. Per-thread zstd contexts (measured gain, small change).
2. Pooled request, reply and extent buffers with the rules of 9.2 (#472),
   together with the read plan (8.5 step 2).
3. One encode of the log record into a pooled buffer, or one `pwritev`.
4. Lookup of pack file handles without the global mutex; no `fstat` scan.
5. The mmap pool for sealed packs and index run files, behind a setting,
   measured against step 2 (9.4 open questions).
6. A global memory budget that includes all pool caps, with counters.
7. The `MemoryGovernor` with the pressure signals of 9.5 (Linux PSI and
   cgroup events, macOS memory pressure source) and the debounce of 9.5a,
   before the mmap pool is on by default.

### 9.7 A pool layer with DI (dependency injection)

All pools are services of the composition root (`App`, Phase 42.1). No pool
is a global or a `static`. The `App` builds them from the `Config` and gives
them to the store factory, so each store, reader and writer uses the pools
of its `App`. A test, a benchmark or an embedding program can replace any
pool through `AppBuilder`.

**Layers:**

| Layer | Crate | Content |
|---|---|---|
| Abstractions | `pools` (std only) | `Pool<T>`, the `Pooled<T>` guard, `PoolStats`, `Shrink`; later `BufferPool`, `MapPool`, `MemoryGovernor`, `PressureSource` |
| Generic implementations | `pools` | `BoundedPool<T>` (a cap in items), `NoPool<T>` (no reuse); later a counting decorator and a poison decorator for tests |
| Domain services | `storage-engine` and others | `Codecs` (zstd contexts); later `Buffers` (request, reply, extent and log buffers by size class), `PackMaps` (mapped sealed packs), `PackFiles` (file handles) |
| Wiring | `slicefs` (`App`, `AppBuilder`, the store factory) | builds the services from `Config`, gives them to every `Store`, prints their stats at unmount |
| Policy | `slicefs` | `MemoryGovernor` with the pressure sources of 9.5; it calls `Shrink` on each registered pool |

**Main types (target shape):**

```rust
pub trait Pool<T: Send>: Send + Sync {
    fn take(&self) -> Option<T>;
    fn give(&self, item: T);
    fn stats(&self) -> PoolStats;
}

pub trait Shrink: Send + Sync {
    fn name(&self) -> &'static str;
    fn shrink_to(&self, keep: usize) -> usize;
}

// Later slices:
pub trait BufferPool: Shrink {
    fn take(&self, min_len: usize) -> PooledBuf<'_>; // len is the bytes written, never more
}
pub trait MapPool: Shrink {
    fn map(&self, file: &FileKey) -> io::Result<Arc<Mapping>>; // read-only, write-once files only
}
pub trait PressureSource: Send + Sync {
    fn next(&self, timeout: Duration) -> Option<Pressure>; // Normal | Warning | Critical
}
pub trait MemoryGovernor: Send + Sync {
    fn register(&self, pool: Arc<dyn Shrink>, low: usize, high: usize);
    fn level(&self) -> Pressure;
}
```

**Implementations for each abstraction:**

| Abstraction | Production | A/B and safe fallback | Tests |
|---|---|---|---|
| `Pool<T>` | `BoundedPool` | `NoPool` | counting decorator |
| `BufferPool` | size classes, per-thread cache then a shared bounded queue | plain allocation | poison decorator: fills a returned buffer with a fixed byte, so a read of stale bytes fails a test |
| `MapPool` | LRU by mapped bytes | `pread` executor | in-memory files |
| `PressureSource` | Linux PSI and cgroup events; macOS dispatch source | none (caps only) | a fake source driven by the test, with virtual time |
| `MemoryGovernor` | budget + levels | caps only | the fake source |

**Rules for the layer:**

1. Dispatch cost: one `dyn` call per take and give is about a few ns; this is
   small against the work per chunk (µs). A path that runs per byte must not
   call the pool.
2. The `Config` has one switch for each pool (`true` or `false`), so each pool
   can be measured against no pool in the same build.
3. Every pool reports `PoolStats` in the stats line at unmount.
4. A new pool lands as a vertical slice: the abstraction, the domain
   service, the wiring in `App`, the switch, the stats, the tests, and a
   measured row in the matrix of this page.

**Slices:**

1. `Codecs` (zstd compress and decompress contexts). Built behind DI, with
   the key `pools` (`true` by default). Measured with the build itself, 3
   rounds, `pools = true` against `pools = false`, MiB/s (daemon CPU ms/MiB):

   | Corpus | Step | `false` | `true` | Change |
   |---|---|---|---|---|
   | random | new 128 KiB | 56 (15.2) | 68 (11.6) | +22% |
   | random | new 1 MiB | 71 (12.2) | 107 (7.7) | +51% |
   | random | dup 1 MiB | 177 (4.8) | 172 (5.0) | about 0 |
   | random | cold read 1 MiB | 318 (4.2) | 316 (4.2) | about 0 |
   | text | new 128 KiB | 49 (17.7) | 67 (12.5) | +37% |
   | text | new 1 MiB | 58 (15.3) | 85 (10.5) | +46% |
   | text | dup 1 MiB | 187 (4.6) | 175 (4.7) | about 0 |
   | text | cold read 1 MiB | 243 (7.0) | 305 (5.0) | +25% |

   Peak RSS: 82-83 MiB against 83-84 MiB. Pool hits: 49,476 of 49,477
   takes of compress contexts. Raw rows:
   `research_notes/SliceFS IO performance/pools-codecs-ab-raw.txt`.
2. `Buffers` for reply and extent buffers, with the read plan (8.5 step 2).
   Measured rows: section 8.2b.
3. `Buffers` for request buffers in vendored fuser, and the log record encode.
4. `PackFiles` without the global mutex.
5. `PackMaps` (9.4), behind its switch, measured against slice 2.
6. `MemoryGovernor`, the pressure sources (9.5) and the debounce (9.5a).
