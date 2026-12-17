# SliceFS and direct disk access: measured facts

Code under test: commit `e122c6b1`. Start times of the runs (UTC, from the raw files): 2026-12-16T23:50:26Z to 2026-12-17T00:29:05Z.

A script writes this whole page: `scripts/bench/vs-direct/make-report.py`
reads the raw output in `research_notes/SliceFS vs direct disk/raw/` and
fills the template `scripts/bench/vs-direct/report-template.md`. The
template holds the text that does not depend on the data. Code with fixed
rules writes every number, table and list that depends on the data. This
page gives facts and their measured causes only. It gives no
recommendation.

Two platforms:

- **Linux**: the kernel FUSE (Filesystem in Userspace) driver, in a Docker
  container (OrbStack) on a Mac.
- **macOS**: FSKit through FUSE-T, on the same Mac.

The CPU count, the OS and kernel versions, and the Docker and FUSE-T
versions are in the run records (section 5.4).

SliceFS runs with its default settings: the chunk profile 4/8/32 KiB
(minimum, average and maximum chunk size of FastCDC), zstd level 3
compression, and the pools on.

## 1. Summary

How to read the table:

- "Direct" is a plain file on the same file system that holds the SliceFS
  store.
- The **time ratio** is the main number. It is the time of SliceFS divided
  by the time of direct access, for the same operation in the same round.
  The table gives the median of the rounds, with the range in brackets.
  A ratio above 1 means SliceFS is slower. A ratio below 1 means SliceFS is
  faster.
- The throughput columns are medians in MiB/s, or files/s for the small
  files. For the snapshot, the columns are seconds.
- For space, the ratio is the size of the SliceFS store divided by the size
  of the direct files. A ratio below 1 means SliceFS uses less disk space.
- On macOS, a "cold" read is not cold on disk (section 5.2).

| Operation | Data | Linux direct | Linux SliceFS | Linux time ratio | macOS direct | macOS SliceFS | macOS time ratio |
|---|---|---|---|---|---|---|---|
| Cold write (new data, fsync) | random (MiB/s) | 460 | 35 | **18.75 [3.01-26.70]** | 1,126 | 94 | **12.24 [5.67-13.87]** |
| Cold write (new data, fsync) | text (MiB/s) | 456 | 40 | **11.27 [1.22-75.72]** | 1,182 | 79 | **15.77 [12.16-17.85]** |
| Warm write (same data, new name, fsync) | random (MiB/s) | 329 | 33 | **10.61 [5.55-11.29]** | 886 | 256 | **3.89 [2.53-4.36]** |
| Warm write (same data, new name, fsync) | text (MiB/s) | 357 | 100 | **3.09 [0.86-7.59]** | 1,070 | 275 | **4.07 [2.72-6.04]** |
| Overwrite in place (same data, fsync) | random (MiB/s) | 947 | 49 | **19.12 [4.88-32.46]** | 1,355 | 108 | **12.62 [6.84-17.85]** |
| Overwrite in place (same data, fsync) | text (MiB/s) | 859 | 46 | **14.14 [2.28-45.83]** | 1,290 | 98 | **13.50 [11.88-16.06]** |
| Cold read | random (MiB/s) | 1,125 | 325 | **3.29 [2.74-3.98]** | 4,577 | 699 | **6.32 [5.19-7.59]** |
| Cold read | text (MiB/s) | 875 | 265 | **3.33 [1.97-4.89]** | 4,571 | 633 | **7.09 [5.04-9.54]** |
| Warm read (again at once) | random (MiB/s) | 5,632 | 474 | **10.14 [5.46-18.65]** | 4,548 | 4,310 | **1.03 [0.95-1.17]** |
| Warm read (again at once) | text (MiB/s) | 5,886 | 293 | **20.34 [18.81-31.63]** | 4,540 | 4,497 | **1.01 [0.69-1.18]** |
| Snapshot of 2 files (direct: full copy) | random (seconds) | 2.22 | 6.43 | **2.48 [0.44-12.08]** | 0.49 | 1.45 | **2.85 [2.43-3.01]** |
| Snapshot of 2 files (direct: full copy) | text (seconds) | 2.00 | 10.66 | **7.41 [0.84-17.63]** | 0.51 | 1.46 | **3.01 [0.23-8.36]** |
| Small files: copy in, then sync | tree (files/s) | 2,298 | 1,160 | **2.13 [0.20-7.08]** | 1,257 | 18 | **66.57 [49.02-88.17]** |
| Small files: cold read | tree (files/s) | 12,992 | 2,879 | **4.85 [3.81-5.64]** | 16,432 | 170 | **115.26 [56.57-421.19]** |
| Small files: warm read | tree (files/s) | 45,073 | 2,597 | **16.15 [14.36-19.54]** | 14,409 | 436 | **38.23 [31.71-55.24]** |
| Space on disk, MiB: 2 files, right after the fsync (SliceFS: with the write log) | random | 512 | 1,024 | **2.00** | 512 | 1,040 | **2.03** |
| Space on disk, MiB: 2 files, right after the fsync (SliceFS: with the write log) | text | 512 | 864 | **1.69** | 512 | 880 | **1.72** |
| Space on disk, MiB: one copy of the data (direct: 1 file; SliceFS: the store after the unmount, which holds 2 files and a snapshot) | random | 256 | 260 | **1.01** | 256 | 260 | **1.01** |
| Space on disk, MiB: one copy of the data (direct: 1 file; SliceFS: the store after the unmount, which holds 2 files and a snapshot) | text | 256 | 102 | **0.40** | 256 | 102 | **0.40** |
| Space on disk, MiB: 2 files + snapshot | random | 1,024 | 260 | **0.25** | 1,024 | 260 | **0.25** |
| Space on disk, MiB: 2 files + snapshot | text | 1,024 | 102 | **0.10** | 1,024 | 102 | **0.10** |
| Space on disk, MiB: tree copy | tree | 47 | 12 | **0.26** | 47 | 13 | **0.27** |

## 2. Where SliceFS is better, worse, or about equal

The lists use fixed rules. A time ratio above 1.10 is "worse", a time ratio
below 0.90 is "better", and a ratio from 0.90 to 1.10 is "about equal
(within noise)". For space, SliceFS is "better" when the store uses fewer
bytes than the direct files, and "worse" when it uses more. Each item gives
the median ratio, its range over the rounds, the throughput and the CPU.
For each "worse" item, it also gives the three largest steps of the profile
(section 3).

### 2.1 Better

- **Linux, space, random data, 2 files with the same content and a snapshot of both, after the unmount:** SliceFS 260 MiB, direct 1,024 MiB (SliceFS / direct = 0.25).
- **Linux, space, text data, 2 files with the same content and a snapshot of both, after the unmount:** SliceFS 102 MiB, direct 1,024 MiB (SliceFS / direct = 0.10).
- **Linux, space, small files, right after the sync (SliceFS: with the write log):** SliceFS 39.7 MiB, direct 47.2 MiB (SliceFS / direct = 0.84).
- **Linux, space, small files, after the unmount:** SliceFS 12.4 MiB, direct 47.2 MiB (SliceFS / direct = 0.26).
- **macOS, space, random data, 2 files with the same content and a snapshot of both, after the unmount:** SliceFS 260 MiB, direct 1,024 MiB (SliceFS / direct = 0.25).
- **macOS, space, text data, 2 files with the same content and a snapshot of both, after the unmount:** SliceFS 102 MiB, direct 1,024 MiB (SliceFS / direct = 0.10).
- **macOS, space, small files, right after the sync (SliceFS: with the write log):** SliceFS 15.4 MiB, direct 47.2 MiB (SliceFS / direct = 0.33).
- **macOS, space, small files, after the unmount:** SliceFS 12.7 MiB, direct 47.2 MiB (SliceFS / direct = 0.27).

### 2.2 Worse

- **Linux, Cold write (new data, fsync), random:** SliceFS needs 18.75x the time of direct access (range 3.01-26.70; 460 MiB/s direct, 35 MiB/s SliceFS). CPU: 20.92 ms per MiB SliceFS (daemon + client), 2.24 ms per MiB direct (client). Largest steps of the daemon CPU (perf): Pack I/O, copies and metadata 30%, Write log 26%, Compression or decompression 24%.
- **macOS, Cold write (new data, fsync), random:** SliceFS needs 12.24x the time of direct access (range 5.67-13.87; 1,126 MiB/s direct, 94 MiB/s SliceFS). CPU: 13.81 ms per MiB SliceFS (daemon + client + FUSE-T), 0.79 ms per MiB direct (client). Largest steps of the busy daemon samples (`sample`): Thread hand-off 42%, Pack I/O, copies and metadata 19%, Write log 14%.
- **Linux, Cold write (new data, fsync), text:** SliceFS needs 11.27x the time of direct access (range 1.22-75.72; 456 MiB/s direct, 40 MiB/s SliceFS). CPU: 22.99 ms per MiB SliceFS (daemon + client), 2.30 ms per MiB direct (client). Largest steps of the daemon CPU (perf): Compression or decompression 59%, Pack I/O, copies and metadata 16%, Write log 13%.
- **macOS, Cold write (new data, fsync), text:** SliceFS needs 15.77x the time of direct access (range 12.16-17.85; 1,182 MiB/s direct, 79 MiB/s SliceFS). CPU: 17.98 ms per MiB SliceFS (daemon + client + FUSE-T), 0.81 ms per MiB direct (client). Largest steps of the busy daemon samples (`sample`): Thread hand-off 36%, Write log 22%, Compression or decompression 20%.
- **Linux, Warm write (same data, new name, fsync), random:** SliceFS needs 10.61x the time of direct access (range 5.55-11.29; 329 MiB/s direct, 33 MiB/s SliceFS). CPU: 20.48 ms per MiB SliceFS (daemon + client), 2.74 ms per MiB direct (client). Largest steps of the daemon CPU (perf): Write log 34%, Pack I/O, copies and metadata 28%, Chunking 10%.
- **macOS, Warm write (same data, new name, fsync), random:** SliceFS needs 3.89x the time of direct access (range 2.53-4.36; 886 MiB/s direct, 256 MiB/s SliceFS). CPU: 9.38 ms per MiB SliceFS (daemon + client + FUSE-T), 0.80 ms per MiB direct (client). Largest steps of the busy daemon samples (`sample`): Thread hand-off 62%, Write log 18%, Pack I/O, copies and metadata 6%.
- **Linux, Warm write (same data, new name, fsync), text:** SliceFS needs 3.09x the time of direct access (range 0.86-7.59; 357 MiB/s direct, 100 MiB/s SliceFS). CPU: 9.49 ms per MiB SliceFS (daemon + client), 1.75 ms per MiB direct (client). Largest steps of the daemon CPU (perf): Write log 48%, Pack I/O, copies and metadata 21%, Chunking 10%.
- **macOS, Warm write (same data, new name, fsync), text:** SliceFS needs 4.07x the time of direct access (range 2.72-6.04; 1,070 MiB/s direct, 275 MiB/s SliceFS). CPU: 9.41 ms per MiB SliceFS (daemon + client + FUSE-T), 0.87 ms per MiB direct (client). Largest steps of the busy daemon samples (`sample`): Write log 67%, Other 19%, Pack I/O, copies and metadata 5%.
- **Linux, Overwrite in place (same data, fsync), random:** SliceFS needs 19.12x the time of direct access (range 4.88-32.46; 947 MiB/s direct, 49 MiB/s SliceFS). CPU: 15.84 ms per MiB SliceFS (daemon + client), 1.05 ms per MiB direct (client).
- **macOS, Overwrite in place (same data, fsync), random:** SliceFS needs 12.62x the time of direct access (range 6.84-17.85; 1,355 MiB/s direct, 108 MiB/s SliceFS). CPU: 15.54 ms per MiB SliceFS (daemon + client + FUSE-T), 0.69 ms per MiB direct (client).
- **Linux, Overwrite in place (same data, fsync), text:** SliceFS needs 14.14x the time of direct access (range 2.28-45.83; 859 MiB/s direct, 46 MiB/s SliceFS). CPU: 21.31 ms per MiB SliceFS (daemon + client), 0.94 ms per MiB direct (client).
- **macOS, Overwrite in place (same data, fsync), text:** SliceFS needs 13.50x the time of direct access (range 11.88-16.06; 1,290 MiB/s direct, 98 MiB/s SliceFS). CPU: 16.39 ms per MiB SliceFS (daemon + client + FUSE-T), 0.70 ms per MiB direct (client).
- **Linux, Cold read, random:** SliceFS needs 3.29x the time of direct access (range 2.74-3.98; 1,125 MiB/s direct, 325 MiB/s SliceFS). CPU: 4.75 ms per MiB SliceFS (daemon + client), 0.89 ms per MiB direct (client). Largest steps of the daemon CPU (perf): Pack I/O, copies and metadata 67%, Hashing 13%, FUSE round trip and kernel 10%.
- **macOS, Cold read, random:** SliceFS needs 6.32x the time of direct access (range 5.19-7.59; 4,577 MiB/s direct, 699 MiB/s SliceFS). CPU: 5.82 ms per MiB SliceFS (daemon + client + FUSE-T), 0.21 ms per MiB direct (client). Largest steps of the busy daemon samples (`sample`): FUSE round trip and kernel 54%, Pack I/O, copies and metadata 19%, Hashing 18%.
- **Linux, Cold read, text:** SliceFS needs 3.33x the time of direct access (range 1.97-4.89; 875 MiB/s direct, 265 MiB/s SliceFS). CPU: 6.30 ms per MiB SliceFS (daemon + client), 1.20 ms per MiB direct (client). Largest steps of the daemon CPU (perf): Compression or decompression 34%, FUSE round trip and kernel 29%, Pack I/O, copies and metadata 23%.
- **macOS, Cold read, text:** SliceFS needs 7.09x the time of direct access (range 5.04-9.54; 4,571 MiB/s direct, 633 MiB/s SliceFS). CPU: 9.30 ms per MiB SliceFS (daemon + client + FUSE-T), 0.21 ms per MiB direct (client). Largest steps of the busy daemon samples (`sample`): Compression or decompression 51%, FUSE round trip and kernel 22%, Hashing 11%.
- **Linux, Warm read (again at once), random:** SliceFS needs 10.14x the time of direct access (range 5.46-18.65; 5,632 MiB/s direct, 474 MiB/s SliceFS). CPU: 3.59 ms per MiB SliceFS (daemon + client), 0.18 ms per MiB direct (client). Largest steps of the daemon CPU (perf): Pack I/O, copies and metadata 41%, FUSE round trip and kernel 24%, Hashing 24%.
- **Linux, Warm read (again at once), text:** SliceFS needs 20.34x the time of direct access (range 18.81-31.63; 5,886 MiB/s direct, 293 MiB/s SliceFS). CPU: 5.85 ms per MiB SliceFS (daemon + client), 0.17 ms per MiB direct (client). Largest steps of the daemon CPU (perf): Compression or decompression 47%, Pack I/O, copies and metadata 17%, FUSE round trip and kernel 14%.
- **Linux, Snapshot of 2 files (direct: full copy), random:** SliceFS needs 2.48x the time of direct access (range 0.44-12.08; 2.22 s direct, 6.43 s SliceFS). CPU: 4.57 ms per MiB SliceFS (daemon + client), 2.13 ms per MiB direct (client).
- **macOS, Snapshot of 2 files (direct: full copy), random:** SliceFS needs 2.85x the time of direct access (range 2.43-3.01; 0.49 s direct, 1.45 s SliceFS). CPU: 0.77 ms per MiB SliceFS (daemon + client + FUSE-T), 0.31 ms per MiB direct (client).
- **Linux, Snapshot of 2 files (direct: full copy), text:** SliceFS needs 7.41x the time of direct access (range 0.84-17.63; 2.00 s direct, 10.66 s SliceFS). CPU: 3.95 ms per MiB SliceFS (daemon + client), 1.51 ms per MiB direct (client).
- **macOS, Snapshot of 2 files (direct: full copy), text:** SliceFS needs 3.01x the time of direct access (range 0.23-8.36; 0.51 s direct, 1.46 s SliceFS). CPU: 0.81 ms per MiB SliceFS (daemon + client + FUSE-T), 0.33 ms per MiB direct (client).
- **Linux, Small files: copy in, then sync, tree:** SliceFS needs 2.13x the time of direct access (range 0.20-7.08; 2,298 files/s direct, 1,160 files/s SliceFS). CPU: 0.69 ms per file SliceFS (daemon + client), 0.18 ms per file direct (client). Largest steps of the daemon CPU (perf): Compression or decompression 24%, Pack I/O, copies and metadata 17%, Write log 17%.
- **macOS, Small files: copy in, then sync, tree:** SliceFS needs 66.57x the time of direct access (range 49.02-88.17; 1,257 files/s direct, 18 files/s SliceFS). CPU: 28.73 ms per file SliceFS (daemon + client + FUSE-T), 0.66 ms per file direct (client). Largest steps of the busy daemon samples (`sample`): Write log 98%, Other 1%, FUSE round trip and kernel 0%.
- **Linux, Small files: cold read, tree:** SliceFS needs 4.85x the time of direct access (range 3.81-5.64; 12,992 files/s direct, 2,879 files/s SliceFS). CPU: 0.32 ms per file SliceFS (daemon + client), 0.08 ms per file direct (client). Largest steps of the daemon CPU (perf): FUSE round trip and kernel 30%, Thread hand-off 25%, Pack I/O, copies and metadata 21%.
- **macOS, Small files: cold read, tree:** SliceFS needs 115.26x the time of direct access (range 56.57-421.19; 16,432 files/s direct, 170 files/s SliceFS). CPU: 7.41 ms per file SliceFS (daemon + client + FUSE-T), 0.07 ms per file direct (client). Largest steps of the busy daemon samples (`sample`): FUSE round trip and kernel 53%, Pack I/O, copies and metadata 21%, Other 20%.
- **Linux, Small files: warm read, tree:** SliceFS needs 16.15x the time of direct access (range 14.36-19.54; 45,073 files/s direct, 2,597 files/s SliceFS). CPU: 0.35 ms per file SliceFS (daemon + client), 0.02 ms per file direct (client).
- **macOS, Small files: warm read, tree:** SliceFS needs 38.23x the time of direct access (range 31.71-55.24; 14,409 files/s direct, 436 files/s SliceFS). CPU: 3.14 ms per file SliceFS (daemon + client + FUSE-T), 0.08 ms per file direct (client).
- **Linux, space, random data, 2 files, right after the fsync (SliceFS: with the write log):** SliceFS 1,024 MiB, direct 512 MiB (SliceFS / direct = 2.00).
- **Linux, space, text data, 2 files, right after the fsync (SliceFS: with the write log):** SliceFS 864 MiB, direct 512 MiB (SliceFS / direct = 1.69).
- **macOS, space, random data, 2 files, right after the fsync (SliceFS: with the write log):** SliceFS 1,040 MiB, direct 512 MiB (SliceFS / direct = 2.03).
- **macOS, space, text data, 2 files, right after the fsync (SliceFS: with the write log):** SliceFS 880 MiB, direct 512 MiB (SliceFS / direct = 1.72).
- **Linux, memory:** direct access has no daemon. The peak RSS of the SliceFS daemon is 82 [80-115] MiB in the write steps and 13 [12-14] MiB in the read steps (median [range]).
- **macOS, memory, write mount:** direct access has no daemon. Over the life of the mount, the SliceFS daemon has a maximum resident set size of 440 [392-505] MiB and a peak memory footprint of 159 [142-203] MiB (median [range]).
- **macOS, memory, read mount:** direct access has no daemon. Over the life of the mount, the SliceFS daemon has a maximum resident set size of 94 [65-123] MiB and a peak memory footprint of 68 [53-75] MiB (median [range]).

### 2.3 About equal (within noise)

- **macOS, Warm read (again at once), random:** SliceFS needs 1.03x the time of direct access (range 0.95-1.17; 4,548 MiB/s direct, 4,310 MiB/s SliceFS). CPU: 0.22 ms per MiB SliceFS (daemon + client + FUSE-T), 0.21 ms per MiB direct (client).
- **macOS, Warm read (again at once), text:** SliceFS needs 1.01x the time of direct access (range 0.69-1.18; 4,540 MiB/s direct, 4,497 MiB/s SliceFS). CPU: 0.21 ms per MiB SliceFS (daemon + client + FUSE-T), 0.21 ms per MiB direct (client).

### 2.4 What SliceFS does that direct access does not

From the design and the code:

- **Deduplication.** SliceFS cuts each file into chunks with FastCDC and
  names each chunk by its BLAKE3 hash. The store keeps one copy of each
  chunk. Two files with the same content, and the snapshot of both, use
  the space of one copy.
- **Compression.** SliceFS compresses each chunk with zstd. Text data gets
  smaller. Random data does not.
- **Snapshots.** A snapshot (`slicefs root commit --snapshot`) writes a new
  commit and a tag. It copies no file data. On the direct side, the
  equivalent is a copy of the files (section 5.1).

## 3. Where the time goes

This section shows the cost of each step of SliceFS for reads, writes and
small files. Each table also gives the gap to direct access in the same
units. Thus you can compare each step with the gap.

### 3.1 How to read the tables

- **Measured** rows come from the runs with no tracer (the rows of
  sections 1 and 4). "Wall time" is the elapsed time of the operation. "Client CPU" is the user and
  kernel time of the process that reads or writes (`dd`, `cp`, `cat`). On
  Linux, the client CPU also includes the kernel FUSE work in the context of
  the client. "Daemon CPU" is the user and kernel time of the SliceFS daemon
  over the operation.
- **Derived** rows: a `perf` profile (Linux) gives the share of each step in
  the daemon CPU. The derived ms/MiB is that share, multiplied by the
  daemon CPU of the measured rows. The profile runs are separate from the
  measured rows, so the tracer does not change the measured rows.
- **Reused** rows: the FUSE floor is the cost of a FUSE request that the
  daemon answers with no work. It was measured at commit `f53bb182` with a
  patch that is not in the repository (`docs/research/io-performance.md`,
  sections 6.4 and 8.2). From `f53bb182` to `e122c6b1`, the vendored
  `fuser` crate only received one new reply method (`ReplyData::data_iov`). The
  request loop did not change. The scripts of this page do not rerun the
  floor.
- The daemon CPU and the client CPU can overlap in time, and the threads
  also wait for the disk and for each other. So the CPU rows do not add up
  to the wall time.
- The profiles of `docs/research/io-performance.md` (sections 2 and 8.2a)
  are from commits before the pools and the read plan. This page does not
  reuse them. All profiles here are new, at the commit in the header of
  this page.
- macOS: `sample` records each thread of the daemon every 1 ms. It also
  records threads that wait. The script drops a sample when its last frame is
  an idle wait (for example `__psynch_cvwait` or `__psynch_mutexwait`). A thread that is blocked in a
  system call such as `fsync` stays in the count. So the macOS shares are
  shares of busy samples, not of CPU time, and the table gives no ms/MiB
  for them. The FUSE-T processes (`go-nfsv4`, `FskitSrvModule`) have their
  own CPU row. `sample` does not profile them.

The steps, and the functions that put a sample into each step (the full
list of patterns is in `steps.tsv`):

| Step | Functions (examples) |
|---|---|
| FUSE round trip and kernel | `fuser::channel` receive and send, `fuser::session`, kernel `fuse_dev_*` |
| Chunking (FastCDC) | `fastcdc::v2020::cut_gear` |
| Hashing (BLAKE3) | `blake3_hash_many_*`, `blake3::ChunkState` |
| Compression or decompression (zstd) | `ZSTD_*`, `HIST_count_*` |
| Index lookup | `storage_engine::index`, `from_buffer` |
| Write log (WAL) and fsync | `slicefs::oplog`, `metadata::wal::journal`, `storage::journal::FileJournal` append and sync, `storage_engine::branch_log` (the journal of a branch) |
| Pack I/O, copies and metadata | `storage_engine` (writer, pack reads and writes), `chunk_store`, `metadata`, `prolly`, the copy of WRITE data into the file buffer (`write_in_cell`), kernel `pread`/`pwrite` copies |
| Reply to the kernel | `fuser::reply`, `ReplyData::data_iov` |
| Thread hand-off | `futex`, the scheduler |
| Other (no step matched) | every sample that matches none of the above |

A sample goes to the first step that matches a frame, from the last frame
(the leaf) to the first frame. So a `memcpy` inside zstd counts as zstd, and
a kernel copy inside the write of the write log counts as write log. The
script skips the wrapper frames that are in every stack (for example
`chunk_store::with_progress` and `slicefs::pool::worker_loop`).

Memory work (`malloc`, `free`, page faults, `munmap`, the buffer pools
`pools::`) is not a step of its own. It counts in the step that holds it, and
the column "Of which memory work" gives its part of that step. For example,
a page fault inside `JournalLog::append` counts as write log, and also in the
memory column of the write log.

### 3.2 Reads

**Linux: Cold read, random data**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.889 | measured |
| Wall time, SliceFS | - | - | 3.123 | measured |
| **Gap to direct (wall)** | - | - | **2.234** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.887 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.594 | measured |
| Daemon CPU, all steps | 100% | 13.8% | 4.160 | measured |
| - Pack I/O, copies and metadata | 67.3% | 13.1% | 2.800 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 13.1% | 0.0% | 0.547 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 10.2% | 0.2% | 0.425 | derived: share x daemon CPU |
| - Other (no step matched) | 4.7% | 0.5% | 0.194 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 2.9% | 0.0% | 0.122 | derived: share x daemon CPU |
| - Index lookup | 1.6% | 0.0% | 0.065 | derived: share x daemon CPU |
| - Compression or decompression (zstd) | 0.2% | 0.0% | 0.007 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.400 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.350 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::fuse_callbacks::MountedFs>::run::<<slicefs::fuse_callbacks::MountedFs as fuser::` 36%, `storage_engine::reader::read_located_into` 34%, `<chunk_store::file::FileReader>::read_into` 8%, `<storage_engine::writer::Writer>::get_many_with` 6%.

Profile samples: 578 (Linux perf, on CPU only).

**Linux: Cold read, text data**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 1.203 | measured |
| Wall time, SliceFS | - | - | 3.771 | measured |
| **Gap to direct (wall)** | - | - | **2.568** | measured |
| Client CPU, direct (user + kernel) | - | - | 1.199 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.555 | measured |
| Daemon CPU, all steps | 100% | 5.6% | 5.742 | measured |
| - Compression or decompression (zstd) | 34.0% | 0.2% | 1.951 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 29.2% | 0.4% | 1.677 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 22.6% | 4.7% | 1.297 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 7.4% | 0.0% | 0.425 | derived: share x daemon CPU |
| - Other (no step matched) | 2.4% | 0.4% | 0.140 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 2.0% | 0.0% | 0.117 | derived: share x daemon CPU |
| - Index lookup | 1.9% | 0.0% | 0.112 | derived: share x daemon CPU |
| - Reply to the kernel | 0.4% | 0.0% | 0.022 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.400 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.350 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `storage_engine::reader::read_located_into` 17%, `<storage_engine::writer::Writer>::get` 16%, `<slicefs::filesystem::SliceFsFilesystem>::read_root_out` 12%, `<storage_engine::writer::Writer>::get_many_with` 10%.

Profile samples: 1027 (Linux perf, on CPU only).

**Linux: Warm read, random data**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.178 | measured |
| Wall time, SliceFS | - | - | 2.148 | measured |
| **Gap to direct (wall)** | - | - | **1.971** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.178 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.684 | measured |
| Daemon CPU, all steps | 100% | 22.2% | 2.910 | measured |
| - Pack I/O, copies and metadata | 41.2% | 21.8% | 1.199 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 24.1% | 0.0% | 0.701 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 24.1% | 0.0% | 0.701 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 4.6% | 0.0% | 0.135 | derived: share x daemon CPU |
| - Index lookup | 2.8% | 0.0% | 0.081 | derived: share x daemon CPU |
| - Other (no step matched) | 2.8% | 0.5% | 0.081 | derived: share x daemon CPU |
| - Compression or decompression (zstd) | 0.5% | 0.0% | 0.013 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.400 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.350 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::fuse_callbacks::MountedFs>::run::<<slicefs::fuse_callbacks::MountedFs as fuser::` 42%, `storage_engine::reader::read_located_into` 31%, `<chunk_store::file::FileReader>::read_into` 6%, `<metadata::pmap::MapTree<u64, slicefs_traits::key::ObjectKey>>::read_with_generation` 4%.

Profile samples: 216 (Linux perf, on CPU only).

**Linux: Warm read, text data**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.170 | measured |
| Wall time, SliceFS | - | - | 3.412 | measured |
| **Gap to direct (wall)** | - | - | **3.242** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.170 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.678 | measured |
| Daemon CPU, all steps | 100% | 6.8% | 5.176 | measured |
| - Compression or decompression (zstd) | 47.2% | 0.0% | 2.442 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 17.0% | 6.1% | 0.882 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 14.1% | 0.5% | 0.732 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 10.2% | 0.0% | 0.529 | derived: share x daemon CPU |
| - Other (no step matched) | 3.9% | 0.2% | 0.203 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 3.9% | 0.0% | 0.203 | derived: share x daemon CPU |
| - Index lookup | 3.4% | 0.0% | 0.176 | derived: share x daemon CPU |
| - Reply to the kernel | 0.2% | 0.0% | 0.009 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.400 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.350 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::fuse_callbacks::MountedFs>::run::<<slicefs::fuse_callbacks::MountedFs as fuser::` 20%, `storage_engine::reader::read_located_into` 20%, `<chunk_store::file::FileReader>::read_into` 15%, `<metadata::pmap::MapTree<u64, slicefs_traits::key::ObjectKey>>::read_with_generation` 10%.

Profile samples: 587 (Linux perf, on CPU only).

**macOS: Cold read, random data**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.219 | measured |
| Wall time, SliceFS | - | - | 1.465 | measured |
| **Gap to direct (wall)** | - | - | **1.246** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.213 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.348 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 3.848 | measured |
| Daemon CPU, all steps | - | 6.3% | 1.582 | measured |
| - FUSE round trip and kernel (request receive, dispatch) | 53.6% | 0.1% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 18.5% | 5.7% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 17.6% | 0.1% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 3.7% | 0.0% | - | sample: on CPU or in a system call |
| - Thread hand-off (futex, scheduler) | 3.3% | 0.0% | - | sample: on CPU or in a system call |
| - Index lookup | 1.8% | 0.0% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 1.5% | 0.4% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `storage_engine::reader::read_located_into` 76%, `Nt5a::raw_vec::RawVecInner::finish_grow::chunk_store` 4%, `slicefs::fuset_watch::is_mounted` 4%, `Nt5a::raw_vec::RawVecInner::finish_grow::storage_engine` 2%.

Profile samples: 788 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).

**macOS: Cold read, text data**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.219 | measured |
| Wall time, SliceFS | - | - | 1.580 | measured |
| **Gap to direct (wall)** | - | - | **1.361** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.209 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.346 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 4.551 | measured |
| Daemon CPU, all steps | - | 9.0% | 4.414 | measured |
| - Compression or decompression (zstd) | 51.5% | 0.0% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 21.5% | 0.0% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 11.3% | 0.2% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 10.7% | 8.0% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 1.7% | 0.8% | - | sample: on CPU or in a system call |
| - Index lookup | 1.3% | 0.0% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 1.3% | 0.0% | - | sample: on CPU or in a system call |
| - Thread hand-off (futex, scheduler) | 0.6% | 0.0% | - | sample: on CPU or in a system call |
| - Reply to the kernel | 0.1% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `N::storage_engine::reader::Decode::put` 67%, `slicefs::fuset_watch::is_mounted` 9%, `storage_engine::reader::read_located_into` 7%, `N::storage_engine::codecs::Codecs::decompress_into` 3%.

Profile samples: 1239 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).

What a SliceFS read must do, and direct access does not (from the code):
for each FUSE READ request of 128 KiB, find the chunks in the file map, find
each chunk in the index, read the pack bytes (`pread`), check the BLAKE3 hash
of each chunk, decompress the chunks that zstd made smaller, and send the
reply through `/dev/fuse`. On Linux, a writable mount does not set
`FOPEN_KEEP_CACHE` when it opens a file, so the kernel drops the cached pages
of the file at each open. A warm read on such a mount then does all of
these steps again.

### 3.3 Writes of new data

**Linux: Cold write (new data), random**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 2.348 | measured |
| Wall time, SliceFS | - | - | 29.191 | measured |
| **Gap to direct (wall)** | - | - | **26.844** | measured |
| Client CPU, direct (user + kernel) | - | - | 2.238 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.648 | measured |
| Daemon CPU, all steps | 100% | 28.3% | 18.496 | measured |
| - Pack I/O, copies and metadata | 29.7% | 12.4% | 5.494 | derived: share x daemon CPU |
| - Write log (WAL) and fsync | 25.7% | 13.9% | 4.761 | derived: share x daemon CPU |
| - Compression or decompression (zstd) | 23.7% | 0.5% | 4.375 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 8.1% | 0.0% | 1.492 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 5.6% | 0.3% | 1.032 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 3.2% | 0.0% | 0.597 | derived: share x daemon CPU |
| - Other (no step matched) | 2.3% | 1.3% | 0.423 | derived: share x daemon CPU |
| - Index lookup | 1.5% | 0.0% | 0.273 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 0.3% | 0.0% | 0.050 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.812 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.200 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<metadata::wal::journal::JournalLog>::append` 15%, `<slicefs::oplog::Record>::encode` 15%, `<slicefs::filesystem::SliceFsFilesystem>::write_in_cell` 11%, `<slicefs::fuse_callbacks::MountedFs as fuser::Filesystem>::write` 10%.

Profile samples: 1488 (Linux perf, on CPU only).

**Linux: Cold write (new data), text**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 3.256 | measured |
| Wall time, SliceFS | - | - | 24.703 | measured |
| **Gap to direct (wall)** | - | - | **21.447** | measured |
| Client CPU, direct (user + kernel) | - | - | 2.299 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.820 | measured |
| Daemon CPU, all steps | 100% | 19.0% | 21.074 | measured |
| - Compression or decompression (zstd) | 59.2% | 0.6% | 12.480 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 15.7% | 8.8% | 3.318 | derived: share x daemon CPU |
| - Write log (WAL) and fsync | 13.0% | 8.4% | 2.738 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 3.6% | 0.1% | 0.769 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 3.5% | 0.0% | 0.748 | derived: share x daemon CPU |
| - Other (no step matched) | 1.9% | 1.0% | 0.400 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 1.8% | 0.0% | 0.379 | derived: share x daemon CPU |
| - Index lookup | 0.7% | 0.0% | 0.147 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 0.4% | 0.0% | 0.095 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.812 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.200 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<metadata::wal::journal::JournalLog>::append` 17%, `<slicefs::filesystem::SliceFsFilesystem>::write_in_cell` 15%, `<chunk_store::file::FileWriter>::write` 12%, `<slicefs::oplog::Record>::encode` 12%.

Profile samples: 2001 (Linux perf, on CPU only).

**macOS: Cold write (new data), random**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.893 | measured |
| Wall time, SliceFS | - | - | 10.604 | measured |
| **Gap to direct (wall)** | - | - | **9.711** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.791 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.793 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 4.766 | measured |
| Daemon CPU, all steps | - | 3.2% | 8.242 | measured |
| - Thread hand-off (futex, scheduler) | 42.2% | 0.0% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 19.3% | 0.7% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 13.8% | 0.8% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 10.1% | 1.1% | - | sample: on CPU or in a system call |
| - Compression or decompression (zstd) | 8.8% | 0.4% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 3.4% | 0.0% | - | sample: on CPU or in a system call |
| - Chunking (FastCDC) | 1.7% | 0.1% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 0.5% | 0.0% | - | sample: on CPU or in a system call |
| - Index lookup | 0.3% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `metadata::wal::journal::JournalLog::drain_held` 21%, `slicefs::filesystem::SliceFsFilesystem::stream_step_in` 13%, `zstd::bulk::compressor::Compressor::compress` 12%, `core::ptr::drop_in_place::slicefs::content::Stream` 10%.

Profile samples: 7157 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).

**macOS: Cold write (new data), text**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.850 | measured |
| Wall time, SliceFS | - | - | 12.693 | measured |
| **Gap to direct (wall)** | - | - | **11.844** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.811 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.766 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 4.570 | measured |
| Daemon CPU, all steps | - | 2.1% | 12.656 | measured |
| - Thread hand-off (futex, scheduler) | 35.9% | 0.0% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 22.5% | 0.4% | - | sample: on CPU or in a system call |
| - Compression or decompression (zstd) | 20.4% | 0.2% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 9.4% | 0.7% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 7.2% | 0.7% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 1.9% | 0.0% | - | sample: on CPU or in a system call |
| - Chunking (FastCDC) | 1.6% | 0.1% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 0.8% | 0.0% | - | sample: on CPU or in a system call |
| - Index lookup | 0.4% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `metadata::wal::journal::JournalLog::drain_held` 13%, `zstd::bulk::compressor::Compressor::compress` 12%, `alloc::sync::Arc::vec::Vec::drop_slow::storage_engine` 10%, `Nt14s::writer::Writer::put_as` 9%.

Profile samples: 8469 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).

What a SliceFS write of new data must do (from the code): receive each FUSE
WRITE request, write the data into the write log (WAL) before the reply,
cut the data into chunks (FastCDC), hash each chunk (BLAKE3), look up each
hash in the index, compress each new chunk (zstd), and append it to a pack
file. At the `fsync` of the client, the daemon syncs the write log. So each
new byte goes to disk twice: once in the write log, once in a pack.

### 3.4 Writes of duplicate data

**Linux: Warm write (duplicate data), random**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 3.066 | measured |
| Wall time, SliceFS | - | - | 30.309 | measured |
| **Gap to direct (wall)** | - | - | **27.242** | measured |
| Client CPU, direct (user + kernel) | - | - | 2.744 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.176 | measured |
| Daemon CPU, all steps | 100% | 43.3% | 19.766 | measured |
| - Write log (WAL) and fsync | 33.7% | 17.3% | 6.658 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 28.3% | 19.7% | 5.588 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 10.1% | 0.2% | 2.001 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 8.2% | 0.0% | 1.621 | derived: share x daemon CPU |
| - Other (no step matched) | 8.2% | 6.1% | 1.621 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 8.0% | 0.0% | 1.587 | derived: share x daemon CPU |
| - Index lookup | 3.5% | 0.0% | 0.690 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.812 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.200 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::filesystem::SliceFsFilesystem>::write_in_cell` 21%, `<metadata::wal::journal::JournalLog>::append` 12%, `<[&[u8]] as alloc::slice::Concat<u8>>::concat` 10%, `<chunk_store::file::FileWriter>::write` 10%.

Profile samples: 573 (Linux perf, on CPU only).

**Linux: Warm write (duplicate data), text**

| Item | Share of daemon CPU | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 3.650 | measured |
| Wall time, SliceFS | - | - | 10.027 | measured |
| **Gap to direct (wall)** | - | - | **6.377** | measured |
| Client CPU, direct (user + kernel) | - | - | 1.754 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.480 | measured |
| Daemon CPU, all steps | 100% | 36.2% | 7.949 | measured |
| - Write log (WAL) and fsync | 47.7% | 18.0% | 3.795 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 21.4% | 15.2% | 1.698 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 9.7% | 0.2% | 0.772 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 7.6% | 0.0% | 0.605 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 5.5% | 0.0% | 0.437 | derived: share x daemon CPU |
| - Other (no step matched) | 5.5% | 2.9% | 0.437 | derived: share x daemon CPU |
| - Index lookup | 2.3% | 0.0% | 0.180 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 0.3% | 0.0% | 0.026 | derived: share x daemon CPU |
| FUSE floor, wall (a reply with no work; reused, not rerun) | - | - | 0.812 | reused |
| FUSE floor, daemon CPU (reused, not rerun) | - | - | 0.200 | reused |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<slicefs::oplog::Record>::encode` 16%, `<slicefs::filesystem::SliceFsFilesystem>::write_in_cell` 14%, `<metadata::wal::journal::JournalLog>::append` 14%, `<slicefs::fuse_callbacks::MountedFs as fuser::Filesystem>::write` 12%.

Profile samples: 618 (Linux perf, on CPU only).

**macOS: Warm write (duplicate data), random**

| Item | Share of busy daemon samples | Of which memory work | ms/MiB | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 1.129 | measured |
| Wall time, SliceFS | - | - | 4.031 | measured |
| **Gap to direct (wall)** | - | - | **2.902** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.803 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.842 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 4.531 | measured |
| Daemon CPU, all steps | - | 6.0% | 4.004 | measured |
| - Thread hand-off (futex, scheduler) | 62.2% | 0.0% | - | sample: on CPU or in a system call |
| - Write log (WAL) and fsync | 18.1% | 1.6% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 6.1% | 0.9% | - | sample: on CPU or in a system call |
| - Chunking (FastCDC) | 4.3% | 0.1% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 3.9% | 0.0% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 3.9% | 3.2% | - | sample: on CPU or in a system call |
| - Index lookup | 0.8% | 0.0% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 0.8% | 0.1% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `metadata::wal::journal::JournalLog::drain_held` 20%, `slicefs::filesystem::SliceFsFilesystem::stream_step_in` 19%, `core::ptr::drop_in_place::slicefs::content::Stream` 12%, `other` 12%.

Profile samples: 3121 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).

A write of duplicate data does the same steps up to the index lookup. The
index finds each chunk, so there is no compression and no pack append. The
write log still gets the full data.

### 3.5 Small files

**Linux: Small files: copy in**

| Item | Share of daemon CPU | Of which memory work | ms/file | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 1.085 | measured |
| Wall time, SliceFS | - | - | 0.874 | measured |
| **Gap to direct (wall)** | - | - | **-0.212** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.176 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.228 | measured |
| Daemon CPU, all steps | 100% | 20.5% | 0.459 | measured |
| - Compression or decompression (zstd) | 23.6% | 6.2% | 0.108 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 16.9% | 7.0% | 0.078 | derived: share x daemon CPU |
| - Write log (WAL) and fsync | 16.5% | 4.9% | 0.076 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 15.4% | 0.0% | 0.070 | derived: share x daemon CPU |
| - FUSE round trip and kernel (request receive, dispatch) | 14.0% | 0.0% | 0.064 | derived: share x daemon CPU |
| - Other (no step matched) | 8.9% | 2.1% | 0.041 | derived: share x daemon CPU |
| - Chunking (FastCDC) | 2.1% | 0.4% | 0.010 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 1.7% | 0.0% | 0.008 | derived: share x daemon CPU |
| - Index lookup | 0.4% | 0.0% | 0.002 | derived: share x daemon CPU |
| - Reply to the kernel | 0.4% | 0.0% | 0.002 | derived: share x daemon CPU |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<zstd::bulk::compressor::Compressor>::compress` 30%, `<storage_engine::writer::Writer>::store_in` 21%, `<storage::journal::FileJournal as storage::Journal>::append` 10%, `<slicefs::oplog::Record>::encode` 8%.

Profile samples: 762 (Linux perf, on CPU only).

**Linux: Small files: cold read**

| Item | Share of daemon CPU | Of which memory work | ms/file | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.077 | measured |
| Wall time, SliceFS | - | - | 0.347 | measured |
| **Gap to direct (wall)** | - | - | **0.270** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.077 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.099 | measured |
| Daemon CPU, all steps | 100% | 5.3% | 0.221 | measured |
| - FUSE round trip and kernel (request receive, dispatch) | 29.6% | 0.9% | 0.065 | derived: share x daemon CPU |
| - Thread hand-off (futex, scheduler) | 25.4% | 0.0% | 0.056 | derived: share x daemon CPU |
| - Pack I/O, copies and metadata | 20.6% | 3.3% | 0.045 | derived: share x daemon CPU |
| - Other (no step matched) | 13.3% | 1.1% | 0.029 | derived: share x daemon CPU |
| - Compression or decompression (zstd) | 7.5% | 0.0% | 0.017 | derived: share x daemon CPU |
| - Hashing (BLAKE3) | 1.8% | 0.0% | 0.004 | derived: share x daemon CPU |
| - Index lookup | 1.5% | 0.0% | 0.003 | derived: share x daemon CPU |
| - Reply to the kernel | 0.4% | 0.0% | 0.001 | derived: share x daemon CPU |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `<fuser::channel::ChannelSender>::send` 17%, `<metadata::pmap::MapTree<u64, slicefs_traits::key::ObjectKey>>::read_with_generation` 7%, `<slicefs::fuse_callbacks::MountedFs as fuser::Filesystem>::release` 7%, `<slicefs::fuse_callbacks::MountedFs>::run::<<slicefs::fuse_callbacks::MountedFs as fuser::` 7%.

Profile samples: 548 (Linux perf, on CPU only).

**macOS: Small files: copy in**

| Item | Share of busy daemon samples | Of which memory work | ms/file | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.840 | measured |
| Wall time, SliceFS | - | - | 55.052 | measured |
| **Gap to direct (wall)** | - | - | **54.212** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.661 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 1.515 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 24.133 | measured |
| Daemon CPU, all steps | - | 0.3% | 3.086 | measured |
| - Write log (WAL) and fsync | 97.6% | 0.0% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 1.2% | 0.1% | - | sample: on CPU or in a system call |
| - FUSE round trip and kernel (request receive, dispatch) | 0.5% | 0.0% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 0.4% | 0.1% | - | sample: on CPU or in a system call |
| - Compression or decompression (zstd) | 0.2% | 0.0% | - | sample: on CPU or in a system call |
| - Chunking (FastCDC) | 0.1% | 0.0% | - | sample: on CPU or in a system call |
| - Hashing (BLAKE3) | 0.1% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `N::core::iter::adapters::flatten::FlatMap::slice::iter::Iter::chunk_store::sync::Mutex::st` 20%, `slicefs::fuset_watch::is_mounted` 20%, `N::metadata::store::DictMetadataStore::lookup_name` 10%, `chunk_store::file::FileWriter::put_node` 10%.

Profile samples: 3480 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).

**macOS: Small files: cold read**

| Item | Share of busy daemon samples | Of which memory work | ms/file | Kind |
|---|---|---|---|---|
| Wall time, direct | - | - | 0.063 | measured |
| Wall time, SliceFS | - | - | 5.887 | measured |
| **Gap to direct (wall)** | - | - | **5.824** | measured |
| Client CPU, direct (user + kernel) | - | - | 0.070 | measured |
| Client CPU, SliceFS (user + kernel, with the kernel FUSE part of the client) | - | - | 0.316 | measured |
| FUSE-T processes CPU (not profiled) | - | - | 6.421 | measured |
| Daemon CPU, all steps | - | 12.0% | 0.677 | measured |
| - FUSE round trip and kernel (request receive, dispatch) | 53.4% | 2.6% | - | sample: on CPU or in a system call |
| - Pack I/O, copies and metadata | 21.4% | 6.4% | - | sample: on CPU or in a system call |
| - Other (no step matched) | 19.5% | 2.6% | - | sample: on CPU or in a system call |
| - Thread hand-off (futex, scheduler) | 3.4% | 0.0% | - | sample: on CPU or in a system call |
| - Reply to the kernel | 1.5% | 0.4% | - | sample: on CPU or in a system call |
| - Index lookup | 0.4% | 0.0% | - | sample: on CPU or in a system call |
| - Compression or decompression (zstd) | 0.4% | 0.0% | - | sample: on CPU or in a system call |

Memory work (allocation, free, page faults, buffer pools) happens under these functions (share of all memory work): `N::metadata::store::DictMetadataStore::lookup_name` 22%, `prolly::tree::get_in` 12%, `slicefs::fuset_watch::is_mounted` 12%, `fuser::channel::ChannelSender::send` 9%.

Profile samples: 266 (macOS sample: every thread every 1 ms; idle waits dropped by the leaf frame; a thread blocked in a system call such as fsync counts as busy).

### 3.6 System calls (Linux, `strace -f -c -w`)

Calls per MiB (or per file) of the SliceFS daemon over each operation, and
of the direct client (`direct_*` rows). The last column is the time in
`fsync` and `fdatasync` (wall time, summed over all threads).

| Run | Unit | Total calls/unit | read | writev | write | pread64 | pwrite64 | fsync | fdatasync | futex | Other | fsync+fdatasync wall, ms/unit |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| cold_read.rand | MiB | 81.4 | 14.2 | 8.0 | 0.0 | 16.5 | 0.0 | 0.0 | 0.0 | 28.6 | 14.1 | 0.000 |
| cold_read.text | MiB | 74.4 | 13.9 | 8.0 | 0.0 | 16.8 | 0.0 | 0.0 | 0.0 | 27.1 | 8.6 | 0.000 |
| cold_write.rand | MiB | 33.6 | 4.0 | 2.0 | 0.5 | 0.0 | 2.0 | 0.1 | 0.0 | 6.6 | 18.3 | 3.706 |
| cold_write.text | MiB | 33.1 | 4.0 | 2.0 | 0.3 | 0.0 | 2.0 | 0.0 | 0.0 | 6.7 | 18.0 | 10.213 |
| direct_cold_read.rand | MiB | 2.2 | 1.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.2 | 0.000 |
| direct_cold_read.text | MiB | 2.2 | 1.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.2 | 0.000 |
| direct_cold_write.rand | MiB | 2.2 | 1.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.2 | 1.465 |
| direct_cold_write.text | MiB | 2.2 | 1.0 | 0.0 | 1.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.0 | 0.2 | 1.693 |
| tree_cold_read | file | 39.1 | 9.5 | 5.3 | 0.0 | 3.1 | 0.0 | 0.0 | 0.0 | 16.7 | 4.5 | 0.000 |
| tree_copy | file | 50.6 | 11.4 | 6.1 | 0.0 | 0.0 | 8.1 | 0.0 | 0.0 | 19.1 | 5.8 | 0.145 |
| warm_read.rand | MiB | 81.0 | 13.9 | 8.0 | 0.0 | 16.5 | 0.0 | 0.0 | 0.0 | 28.6 | 14.0 | 0.000 |
| warm_read.text | MiB | 73.5 | 13.6 | 8.0 | 0.0 | 16.8 | 0.0 | 0.0 | 0.0 | 26.8 | 8.3 | 0.000 |
| warm_write.rand | MiB | 29.8 | 4.1 | 2.0 | 0.0 | 0.0 | 2.0 | 0.0 | 0.0 | 6.6 | 15.1 | 21.122 |
| warm_write.text | MiB | 29.5 | 4.0 | 2.0 | 0.1 | 0.0 | 2.0 | 0.0 | 0.0 | 6.4 | 14.9 | 3.716 |

## 4. All rows

### 4.1 Linux

Throughput (median [range]), time ratio, CPU per unit (direct: the client;
SliceFS: the daemon plus the client), and the peak RSS of the daemon.

| Operation | Data | Direct | SliceFS | Time ratio | CPU direct, ms/unit | CPU SliceFS, ms/unit | CPU ratio | SliceFS peak RSS, MiB |
|---|---|---|---|---|---|---|---|---|
| Cold write (new data, fsync) | random (MiB/s) | 460 [118-1,016] | 35 [18-39] | 18.75 [3.01-26.70] | 2.24 | 20.92 | 9.3 | 81 |
| Cold write (new data, fsync) | text (MiB/s) | 456 [57-1,128] | 40 [15-47] | 11.27 [1.22-75.72] | 2.30 | 22.99 | 10.0 | 82 |
| Warm write (same data, new name, fsync) | random (MiB/s) | 329 [189-755] | 33 [30-67] | 10.61 [5.55-11.29] | 2.74 | 20.48 | 7.5 | 82 |
| Warm write (same data, new name, fsync) | text (MiB/s) | 357 [83-736] | 100 [96-121] | 3.09 [0.86-7.59] | 1.75 | 9.49 | 5.4 | 82 |
| Overwrite in place (same data, fsync) | random (MiB/s) | 947 [226-1,354] | 49 [34-65] | 19.12 [4.88-32.46] | 1.05 | 15.84 | 15.1 | 113 |
| Overwrite in place (same data, fsync) | text (MiB/s) | 859 [93-1,103] | 46 [22-76] | 14.14 [2.28-45.83] | 0.94 | 21.31 | 22.7 | 114 |
| Cold read | random (MiB/s) | 1,125 [692-1,174] | 325 [206-406] | 3.29 [2.74-3.98] | 0.89 | 4.75 | 5.4 | 13 |
| Cold read | text (MiB/s) | 875 [627-1,169] | 265 [239-318] | 3.33 [1.97-4.89] | 1.20 | 6.30 | 5.3 | 12 |
| Warm read (again at once) | random (MiB/s) | 5,632 [2,246-5,953] | 474 [319-577] | 10.14 [5.46-18.65] | 0.18 | 3.59 | 20.2 | 13 |
| Warm read (again at once) | text (MiB/s) | 5,886 [5,565-6,095] | 293 [176-316] | 20.34 [18.81-31.63] | 0.17 | 5.85 | 34.4 | 12 |
| Snapshot of 2 files (direct: full copy) | random (seconds) | 2.22 [1.83-2.88] | 6.43 [0.81-23.54] | 2.48 [0.44-12.08] | 2.13 | 4.57 | 2.1 | 113 |
| Snapshot of 2 files (direct: full copy) | text (seconds) | 2.00 [1.08-2.66] | 10.66 [1.82-30.74] | 7.41 [0.84-17.63] | 1.51 | 3.95 | 2.6 | 98 |
| Small files: copy in, then sync | tree (files/s) | 2,298 [113-9,170] | 1,160 [577-1,812] | 2.13 [0.20-7.08] | 0.18 | 0.69 | 3.9 | 27 |
| Small files: cold read | tree (files/s) | 12,992 [10,862-14,713] | 2,879 [2,171-2,958] | 4.85 [3.81-5.64] | 0.08 | 0.32 | 4.2 | 12 |
| Small files: warm read | tree (files/s) | 45,073 [37,913-52,573] | 2,597 [2,418-3,359] | 16.15 [14.36-19.54] | 0.02 | 0.35 | 15.0 | 12 |

CPU split, median [range]:

| Operation | Data | Direct client | SliceFS client | SliceFS daemon | Unit |
|---|---|---|---|---|---|
| Cold write (new data, fsync) | random | 2.24 [0.94-8.02] | 1.65 [1.07-2.64] | 18.50 [14.22-21.33] | ms/MiB |
| Cold write (new data, fsync) | text | 2.30 [0.76-16.90] | 1.82 [1.20-2.64] | 21.07 [17.46-33.01] | ms/MiB |
| Warm write (same data, new name, fsync) | random | 2.74 [1.15-5.19] | 1.18 [0.64-1.83] | 19.77 [8.48-26.80] | ms/MiB |
| Warm write (same data, new name, fsync) | text | 1.75 [0.96-5.38] | 1.48 [0.80-1.65] | 7.95 [7.38-8.75] | ms/MiB |
| Overwrite in place (same data, fsync) | random | 1.05 [0.60-3.83] | 0.91 [0.68-1.36] | 14.98 [13.16-26.48] | ms/MiB |
| Overwrite in place (same data, fsync) | text | 0.94 [0.71-8.59] | 0.77 [0.63-0.96] | 20.51 [11.95-31.13] | ms/MiB |
| Cold read | random | 0.89 [0.85-1.45] | 0.59 [0.56-0.62] | 4.16 [3.12-7.07] | ms/MiB |
| Cold read | text | 1.20 [0.86-1.59] | 0.55 [0.46-0.63] | 5.74 [4.88-6.21] | ms/MiB |
| Warm read (again at once) | random | 0.18 [0.17-0.45] | 0.68 [0.64-0.71] | 2.91 [2.23-4.30] | ms/MiB |
| Warm read (again at once) | text | 0.17 [0.16-0.18] | 0.68 [0.62-0.92] | 5.18 [4.45-9.26] | ms/MiB |
| Snapshot of 2 files (direct: full copy) | random | 2.13 [1.49-2.37] | 0.02 [0.02-0.06] | 4.55 [1.07-6.41] | ms/MiB |
| Snapshot of 2 files (direct: full copy) | text | 1.51 [0.30-3.79] | 0.03 [0.01-0.05] | 3.93 [2.27-9.41] | ms/MiB |
| Small files: copy in, then sync | tree | 0.18 [0.09-0.71] | 0.23 [0.16-0.24] | 0.46 [0.36-0.57] | ms/file |
| Small files: cold read | tree | 0.08 [0.07-0.09] | 0.10 [0.09-0.12] | 0.22 [0.21-0.29] | ms/file |
| Small files: warm read | tree | 0.02 [0.02-0.03] | 0.11 [0.08-0.13] | 0.24 [0.20-0.26] | ms/file |

Space on disk (`du -sk`, the blocks in use):

| Data | State | Logical data, MiB | Direct, MiB | SliceFS, MiB | SliceFS / direct |
|---|---|---|---|---|---|
| random | 2 files, after fsync (SliceFS: with the write log) | 512 | 512.0 | 1,024.0 | 2.00 |
| random | 2 files + a snapshot (SliceFS: after unmount) | 1,024 | 1,024.0 | 259.8 | 0.25 |
| text | 2 files, after fsync (SliceFS: with the write log) | 512 | 512.0 | 864.1 | 1.69 |
| text | 2 files + a snapshot (SliceFS: after unmount) | 1,024 | 1,024.0 | 101.8 | 0.10 |
| tree | tree, after sync (SliceFS: with the write log) | - | 47.2 | 39.7 | 0.84 |
| tree | tree, after unmount | - | 47.2 | 12.4 | 0.26 |

Small files:

| Operation | Direct files/s | SliceFS files/s | Direct MiB/s | SliceFS MiB/s | Time ratio | Direct CPU ms/file | SliceFS CPU ms/file |
|---|---|---|---|---|---|---|---|
| Small files: copy in, then sync | 2,298 | 1,160 | 22.7 | 11.4 | 2.13 [0.20-7.08] | 0.176 | 0.689 |
| Small files: cold read | 12,992 | 2,879 | 128.2 | 28.4 | 4.85 [3.81-5.64] | 0.077 | 0.320 |
| Small files: warm read | 45,073 | 2,597 | 444.6 | 25.6 | 16.15 [14.36-19.54] | 0.024 | 0.355 |

### 4.2 macOS

The peak RSS on macOS is the "maximum resident set size" of
`/usr/bin/time -l` over the whole life of the daemon: one value for the
write mount and one for the read mount.

| Operation | Data | Direct | SliceFS | Time ratio | CPU direct, ms/unit | CPU SliceFS, ms/unit | CPU ratio | SliceFS peak RSS, MiB |
|---|---|---|---|---|---|---|---|---|
| Cold write (new data, fsync) | random (MiB/s) | 1,126 [684-1,261] | 94 [86-121] | 12.24 [5.67-13.87] | 0.79 | 13.81 | 17.5 | 440 |
| Cold write (new data, fsync) | text (MiB/s) | 1,182 [981-1,286] | 79 [62-85] | 15.77 [12.16-17.85] | 0.81 | 17.98 | 22.2 | 440 |
| Warm write (same data, new name, fsync) | random (MiB/s) | 886 [780-1,231] | 256 [202-353] | 3.89 [2.53-4.36] | 0.80 | 9.38 | 11.7 | 440 |
| Warm write (same data, new name, fsync) | text (MiB/s) | 1,070 [842-1,274] | 275 [187-324] | 4.07 [2.72-6.04] | 0.87 | 9.41 | 10.8 | 440 |
| Overwrite in place (same data, fsync) | random (MiB/s) | 1,355 [780-1,480] | 108 [74-127] | 12.62 [6.84-17.85] | 0.69 | 15.54 | 22.6 | 440 |
| Overwrite in place (same data, fsync) | text (MiB/s) | 1,290 [1,185-1,333] | 98 [74-109] | 13.50 [11.88-16.06] | 0.70 | 16.39 | 23.3 | 440 |
| Cold read | random (MiB/s) | 4,577 [4,000-4,830] | 699 [582-931] | 6.32 [5.19-7.59] | 0.21 | 5.82 | 27.3 | 72 |
| Cold read | text (MiB/s) | 4,571 [3,241-4,741] | 633 [479-694] | 7.09 [5.04-9.54] | 0.21 | 9.30 | 44.5 | 114 |
| Warm read (again at once) | random (MiB/s) | 4,548 [4,129-4,923] | 4,310 [4,063-4,741] | 1.03 [0.95-1.17] | 0.21 | 0.22 | 1.0 | 72 |
| Warm read (again at once) | text (MiB/s) | 4,540 [3,200-5,120] | 4,497 [4,339-4,655] | 1.01 [0.69-1.18] | 0.21 | 0.21 | 1.0 | 114 |
| Snapshot of 2 files (direct: full copy) | random (seconds) | 0.49 [0.44-0.68] | 1.45 [1.23-1.64] | 2.85 [2.43-3.01] | 0.31 | 0.77 | 2.5 | 440 |
| Snapshot of 2 files (direct: full copy) | text (seconds) | 0.51 [0.42-6.38] | 1.46 [1.23-4.50] | 3.01 [0.23-8.36] | 0.33 | 0.81 | 2.5 | 440 |
| Small files: copy in, then sync | tree (files/s) | 1,257 [738-1,573] | 18 [15-20] | 66.57 [49.02-88.17] | 0.66 | 28.73 | 43.5 | 76 |
| Small files: cold read | tree (files/s) | 16,432 [12,572-19,675] | 170 [30-237] | 115.26 [56.57-421.19] | 0.07 | 7.41 | 105.9 | 33 |
| Small files: warm read | tree (files/s) | 14,409 [12,653-19,675] | 436 [229-472] | 38.23 [31.71-55.24] | 0.08 | 3.14 | 41.3 | 33 |

CPU split, median [range]. "FUSE-T processes" is the CPU of `go-nfsv4` and
`FskitSrvModule` of the mount, plus the change of the shared `fskitd`
process.

| Operation | Data | Direct client | SliceFS client | SliceFS daemon | FUSE-T processes | Unit |
|---|---|---|---|---|---|---|
| Cold write (new data, fsync) | random | 0.79 [0.76-0.90] | 0.79 [0.72-0.88] | 8.24 [7.07-8.75] | 4.77 [4.06-5.08] | ms/MiB |
| Cold write (new data, fsync) | text | 0.81 [0.75-0.90] | 0.77 [0.72-0.88] | 12.66 [11.84-14.49] | 4.57 [4.22-5.04] | ms/MiB |
| Warm write (same data, new name, fsync) | random | 0.80 [0.77-0.93] | 0.84 [0.74-0.92] | 4.00 [3.63-4.30] | 4.53 [3.95-5.00] | ms/MiB |
| Warm write (same data, new name, fsync) | text | 0.87 [0.75-0.92] | 0.82 [0.74-0.84] | 4.00 [3.79-4.14] | 4.57 [4.22-4.61] | ms/MiB |
| Overwrite in place (same data, fsync) | random | 0.69 [0.64-0.79] | 0.70 [0.63-0.80] | 10.18 [8.87-12.81] | 4.67 [4.18-5.70] | ms/MiB |
| Overwrite in place (same data, fsync) | text | 0.70 [0.68-0.72] | 0.74 [0.70-0.79] | 11.05 [9.26-12.89] | 4.59 [4.18-5.51] | ms/MiB |
| Cold read | random | 0.21 [0.20-0.23] | 0.35 [0.32-0.37] | 1.58 [1.52-1.64] | 3.85 [3.63-4.53] | ms/MiB |
| Cold read | text | 0.21 [0.20-0.22] | 0.35 [0.33-0.36] | 4.41 [4.30-4.49] | 4.55 [4.41-4.69] | ms/MiB |
| Warm read (again at once) | random | 0.21 [0.20-0.23] | 0.22 [0.20-0.23] | 0.00 [0.00-0.00] | 0.00 [0.00-0.00] | ms/MiB |
| Warm read (again at once) | text | 0.21 [0.19-0.23] | 0.21 [0.20-0.22] | 0.00 [0.00-0.00] | 0.00 [0.00-0.04] | ms/MiB |
| Snapshot of 2 files (direct: full copy) | random | 0.31 [0.27-0.41] | 0.04 [0.04-0.04] | 0.71 [0.64-0.78] | 0.02 [0.00-0.04] | ms/MiB |
| Snapshot of 2 files (direct: full copy) | text | 0.33 [0.27-0.37] | 0.04 [0.03-0.05] | 0.75 [0.61-0.84] | 0.02 [0.00-0.10] | ms/MiB |
| Small files: copy in, then sync | tree | 0.66 [0.60-0.84] | 1.51 [1.35-1.64] | 3.09 [2.79-3.39] | 24.13 [21.06-27.21] | ms/file |
| Small files: cold read | tree | 0.07 [0.06-0.08] | 0.32 [0.26-0.38] | 0.68 [0.56-1.06] | 6.42 [5.26-7.47] | ms/file |
| Small files: warm read | tree | 0.08 [0.06-0.08] | 0.19 [0.18-0.23] | 0.35 [0.33-0.40] | 2.60 [2.49-2.92] | ms/file |

| Data | State | Logical data, MiB | Direct, MiB | SliceFS, MiB | SliceFS / direct |
|---|---|---|---|---|---|
| random | 2 files, after fsync (SliceFS: with the write log) | 512 | 512.0 | 1,040.0 | 2.03 |
| random | 2 files + a snapshot (SliceFS: after unmount) | 1,024 | 1,024.0 | 259.8 | 0.25 |
| text | 2 files, after fsync (SliceFS: with the write log) | 512 | 512.0 | 880.0 | 1.72 |
| text | 2 files + a snapshot (SliceFS: after unmount) | 1,024 | 1,024.0 | 101.8 | 0.10 |
| tree | tree, after sync (SliceFS: with the write log) | - | 47.2 | 15.4 | 0.33 |
| tree | tree, after unmount | - | 47.2 | 12.7 | 0.27 |

| Operation | Direct files/s | SliceFS files/s | Direct MiB/s | SliceFS MiB/s | Time ratio | Direct CPU ms/file | SliceFS CPU ms/file |
|---|---|---|---|---|---|---|---|
| Small files: copy in, then sync | 1,257 | 18 | 12.4 | 0.2 | 66.57 [49.02-88.17] | 0.661 | 28.735 |
| Small files: cold read | 16,432 | 170 | 162.0 | 1.7 | 115.26 [56.57-421.19] | 0.070 | 7.414 |
| Small files: warm read | 14,409 | 436 | 142.1 | 4.3 | 38.23 [31.71-55.24] | 0.076 | 3.139 |

## 5. Method

### 5.1 Terms

| Term | Meaning, for direct access and for SliceFS |
|---|---|
| Cold write | New data: a fresh store, a freshly started daemon (SliceFS), the page cache dropped first (Linux). `dd bs=1M conv=fsync` from the data file to a new file. On Linux, both sides also read the data file from disk in the same timed step, because the drop of the page cache also drops the data file. |
| Warm write | At once after the cold write, the same content to a new file name, with the same `fsync`. For SliceFS this is duplicate data in the same running daemon. |
| Overwrite | The same content over the same file, `dd conv=notrunc,fsync`. |
| Snapshot | SliceFS: `slicefs root commit STORE bench --snapshot` on the mounted store (a commit and a tag). Direct: a copy of the 2 files, then `sync` (Linux: `cp -R --reflink=never`, a full copy; macOS: `cp -R`). |
| Cold read | The page cache dropped (Linux: `echo 3 > /proc/sys/vm/drop_caches`), and for SliceFS a freshly started daemon. `dd bs=1M` to `/dev/null`. |
| Warm read | The same file read again at once. |
| Small files: copy | `cp -R` of a tree of small files into an empty directory, then `sync`. |
| Small files: read | `find -type f -print0 \| xargs -0 cat > /dev/null` over the copied tree; cold (as a cold read), then warm (at once again). |
| Peak RSS | The resident set size: the memory of the daemon in RAM. Linux: `VmHWM` of the daemon, reset before each step (`echo 5 > /proc/PID/clear_refs`). macOS: see section 4.2. |
| Space | `du -sk` of the direct directory, and of the store directory (with its write log). |

### 5.2 The two platforms

- **Linux.** The container runs through
  `scripts/docker-linux-test/run.sh cold-read`, a privileged mode, so that
  the script can drop the page cache. The data and the stores are on the
  file system of the container (overlayfs on the disk of the OrbStack VM).
  The VM disk is a file on the Mac. The macOS file cache can hold blocks of
  that file, so a Linux "cold" read reads from the VM disk, which can be
  faster than the physical disk. This is the same for direct access and for
  SliceFS.
- **macOS.** `sudo purge` needs a password, so the script cannot drop the
  OS file cache. On macOS, "cold" means a freshly started daemon (SliceFS)
  only. The bytes on disk (the data file, the pack files, the direct file)
  can come from the file cache, for both sides. So the macOS cold read
  measures the cost of the SliceFS path over the same cached bytes. The
  store and the direct files are on the same APFS volume.
- **Data sets.** The Linux part makes them, and the macOS part uses the
  same files. `make-report.py` stops when the SHA-256 values of the two
  platforms differ. Random data: AES-128-CTR
  of zeros, with a key from the SHA-256 of a fixed seed (it does not
  compress and has no repeats). Text data: a sorted tar of `/usr/lib`,
  `/usr/share` and `/usr/include` of the pinned test image, cut to the file
  size (it compresses). Small files: the first 4,000 names in a sorted list
  of the regular files of `/usr/include` of the image. The count of files
  after the extraction, the size and the SHA-256 of each data set are in the
  run records (section 5.4). The tree can have fewer files on macOS: APFS
  does not keep two names that differ only in upper and lower case.
- **Order.** In each round, the direct step and the SliceFS step of a row
  run one after the other. The order changes in each round (odd rounds:
  direct first; even rounds: SliceFS first). With 4 rounds, each order runs
  twice.
- **Profiles.** After the measured rows, one more pass runs each operation
  under `strace -f -c -w` and then under `perf record -F 499 --call-graph
  dwarf`, attached to the daemon while it runs. On macOS, `sample` records the
  daemon for 5 s from 1 s before each operation. These runs give shares and
  counts only. They do not give the measured rows.

### 5.3 Limits and noise

- The scripts do not wait for a quiet host. They record the host load
  (section 5.4), as information only. The ratios compare the two sides of a
  row in the same round, one right after the other.
- One machine. A different disk, CPU or OS version gives different numbers.
- Other containers in the same Docker VM can drop the page cache of the VM
  (for example other benchmarks in the privileged mode of `run.sh`). Then a
  "warm" step on Linux can read from disk.
- One client at a time (`dd`, `cp`, `cat` with one request in flight).
  Parallel clients are not measured.
- The direct client CPU does not include the kernel writeback threads.
- The direct snapshot on Linux is a full copy (`cp -R --reflink=never`).
  On macOS it is `cp -R`. On a file system that can clone files (APFS can),
  a clone takes almost no time and almost no new space, and `du` still
  counts the blocks of both files.
- The SliceFS space after the `fsync` includes the write log. The space
  after the unmount is after the commit, when the write log is empty.
- Daemon CPU comes from `/proc/PID/stat` (Linux) and `ps -o cputime`
  (macOS), in steps of 10 ms.
- The perf profile sees CPU only. Time that a thread waits for the disk is
  not in the shares.
- The functions that the compiler inlined count in the step of the function
  that holds them.

Rows with a large spread. The rule: the slowest round of one side of a row
took more than 1.5 times the time of its fastest round.

- Linux, Cold write (new data, fsync), random, direct: the slowest round took 8.62x the time of the fastest round.
- Linux, Cold write (new data, fsync), random, SliceFS: the slowest round took 2.19x the time of the fastest round.
- macOS, Cold write (new data, fsync), random, direct: the slowest round took 1.84x the time of the fastest round.
- Linux, Cold write (new data, fsync), text, direct: the slowest round took 19.78x the time of the fastest round.
- Linux, Cold write (new data, fsync), text, SliceFS: the slowest round took 3.14x the time of the fastest round.
- Linux, Warm write (same data, new name, fsync), random, direct: the slowest round took 4.00x the time of the fastest round.
- Linux, Warm write (same data, new name, fsync), random, SliceFS: the slowest round took 2.24x the time of the fastest round.
- macOS, Warm write (same data, new name, fsync), random, direct: the slowest round took 1.58x the time of the fastest round.
- macOS, Warm write (same data, new name, fsync), random, SliceFS: the slowest round took 1.75x the time of the fastest round.
- Linux, Warm write (same data, new name, fsync), text, direct: the slowest round took 8.91x the time of the fastest round.
- macOS, Warm write (same data, new name, fsync), text, direct: the slowest round took 1.51x the time of the fastest round.
- macOS, Warm write (same data, new name, fsync), text, SliceFS: the slowest round took 1.74x the time of the fastest round.
- Linux, Overwrite in place (same data, fsync), random, direct: the slowest round took 6.01x the time of the fastest round.
- Linux, Overwrite in place (same data, fsync), random, SliceFS: the slowest round took 1.89x the time of the fastest round.
- macOS, Overwrite in place (same data, fsync), random, direct: the slowest round took 1.90x the time of the fastest round.
- macOS, Overwrite in place (same data, fsync), random, SliceFS: the slowest round took 1.71x the time of the fastest round.
- Linux, Overwrite in place (same data, fsync), text, direct: the slowest round took 11.82x the time of the fastest round.
- Linux, Overwrite in place (same data, fsync), text, SliceFS: the slowest round took 3.45x the time of the fastest round.
- Linux, Cold read, random, direct: the slowest round took 1.70x the time of the fastest round.
- Linux, Cold read, random, SliceFS: the slowest round took 1.97x the time of the fastest round.
- macOS, Cold read, random, SliceFS: the slowest round took 1.60x the time of the fastest round.
- Linux, Cold read, text, direct: the slowest round took 1.86x the time of the fastest round.
- Linux, Warm read (again at once), random, direct: the slowest round took 2.65x the time of the fastest round.
- Linux, Warm read (again at once), random, SliceFS: the slowest round took 1.81x the time of the fastest round.
- Linux, Warm read (again at once), text, SliceFS: the slowest round took 1.80x the time of the fastest round.
- macOS, Warm read (again at once), text, direct: the slowest round took 1.60x the time of the fastest round.
- Linux, Snapshot of 2 files (direct: full copy), random, direct: the slowest round took 1.57x the time of the fastest round.
- Linux, Snapshot of 2 files (direct: full copy), random, SliceFS: the slowest round took 29.06x the time of the fastest round.
- macOS, Snapshot of 2 files (direct: full copy), random, direct: the slowest round took 1.53x the time of the fastest round.
- Linux, Snapshot of 2 files (direct: full copy), text, direct: the slowest round took 2.45x the time of the fastest round.
- Linux, Snapshot of 2 files (direct: full copy), text, SliceFS: the slowest round took 16.93x the time of the fastest round.
- macOS, Snapshot of 2 files (direct: full copy), text, direct: the slowest round took 15.12x the time of the fastest round.
- macOS, Snapshot of 2 files (direct: full copy), text, SliceFS: the slowest round took 3.66x the time of the fastest round.
- Linux, Small files: copy in, then sync, tree, direct: the slowest round took 80.79x the time of the fastest round.
- Linux, Small files: copy in, then sync, tree, SliceFS: the slowest round took 3.14x the time of the fastest round.
- macOS, Small files: copy in, then sync, tree, direct: the slowest round took 2.13x the time of the fastest round.
- macOS, Small files: cold read, tree, direct: the slowest round took 1.56x the time of the fastest round.
- macOS, Small files: cold read, tree, SliceFS: the slowest round took 7.93x the time of the fastest round.
- macOS, Small files: warm read, tree, direct: the slowest round took 1.55x the time of the fastest round.
- macOS, Small files: warm read, tree, SliceFS: the slowest round took 2.06x the time of the fastest round.

### 5.4 Run records

The commit, the OS and kernel, the CPU count, the Docker and FUSE-T
versions, the data hashes, the command lines and the host load samples.

```text
== run-linux.sh date=2026-12-17T00:27:16Z
COMMIT e122c6b1 (code; tree b66e3c2f)
CMD scripts/bench/vs-direct/run-linux.sh 
CMD inner: scripts/docker-linux-test/run.sh cold-read scripts/bench/vs-direct/linux-in.sh /out 
HOSTOS Darwin 25.2.0 26.2 cpus=32
DOCKER server=29.8.2 os=OrbStack kernel=7.2.12-orbstack-00394-gbecdd6130068 ncpu=32 mem=16837275648
DATA made
DATA params mib=256 seed=slicefs-bench-1 tree=usr/include:4000
DATA 3e5f3c8015daa3a456ac3303d238e25c6640f670eb4fb08eec3bf580192b6b1a  rand.bin
DATA ccc62aa5790ab95b2c344154fed1b68ca456e255e4f9049cd64a2bcfc972bdc4  text.bin
DATA e0a26a35b5f9d5fb1f3a519df1b2e373b8d4390039aa456636c4c6da200ea63e  tree.tar
DATA tree files=3943 apparent_kib=39830 dirs=194
== timing rows: rounds=4 mib=256 quick=0 date=2026-12-17T00:29:05Z
HOST plat=linux nproc=32 kernel=7.2.12-orbstack-00394-gbecdd6130068 load=5.92 3.40 3.12 2/833 3742 mem_kib=16442652
HOST plat=linux workfs=overlayfs backing=overlay 459G
HOST plat=linux store_profile=default(4/8/32) compression=default pools=default
LOAD samples: 33; first: LOAD host 00:27:17 { 25.64 28.23 38.87 }; last: LOAD host 00:43:19 { 22.68 25.08 30.83 }
failed rows: 0
```

```text
== run-macos.sh date=2026-12-16T23:50:26Z rounds=4 mib=256 quick=0
COMMIT e122c6b1 (code; tree 55c101d9)
CMD scripts/bench/vs-direct/run-macos.sh 
HOST plat=macos os=26.2 kernel=25.2.0 cpus=32 cpu=Intel(R)_Xeon(R)_W-3245_CPU_@_3.20GHz mem_mib=196608 load=28.95
HOST plat=macos fuset=org.fuse-t.core.1.2.9 org.fuse-t.fskit.1.2.9 org.fuse-t.1.0.54  backend=fskit purge=no workfs=APFS
HOST plat=macos store_profile=default(4/8/32) compression=default pools=default
DATA params mib=256 seed=slicefs-bench-1 tree=usr/include:4000
DATA 3e5f3c8015daa3a456ac3303d238e25c6640f670eb4fb08eec3bf580192b6b1a  rand.bin
DATA ccc62aa5790ab95b2c344154fed1b68ca456e255e4f9049cd64a2bcfc972bdc4  text.bin
DATA e0a26a35b5f9d5fb1f3a519df1b2e373b8d4390039aa456636c4c6da200ea63e  tree.tar
DATA tree files=3935 apparent_kib=39735
LOAD samples: 74; first: LOAD host 23:50:20 { 29.55 37.58 39.99 }; last: LOAD host 00:26:54 { 23.26 28.06 39.07 }
failed rows: 0
```

## 6. How to reproduce

Two steps, both scripts. No step needs a command by hand, and nothing else
writes this page.

1. Measure: `run-all.sh` runs the Linux part, then the macOS part, and
   writes the raw output.
2. Write the page: `make-report.py` reads the raw output and writes this
   page. The same raw output gives the same page, byte for byte.

```sh
# Step 1: measure (Linux, then macOS)
scripts/bench/vs-direct/run-all.sh

# Step 2: write this page from the raw output
python3 -I scripts/bench/vs-direct/make-report.py "research_notes/SliceFS vs direct disk/raw"

# Check that this page matches the raw output (exit 1 if not)
python3 -I scripts/bench/vs-direct/make-report.py "research_notes/SliceFS vs direct disk/raw" --check

# A fast check of the scripts: 1 round, 32 MiB, 300 small files;
# raw output in research_notes/SliceFS vs direct disk/raw-quick
scripts/bench/vs-direct/run-all.sh --quick

# One platform
scripts/bench/vs-direct/run-linux.sh [--quick] [--rounds N]
scripts/bench/vs-direct/run-macos.sh --data DIR [--quick] [--rounds N]
```

`run-all.sh` also writes `tables.md` (all the tables) into the raw folder
with `make-tables.py`. The map from profile functions to steps is
`scripts/bench/vs-direct/steps.tsv`.

Needs: Docker (the Linux part runs only through
`scripts/docker-linux-test/run.sh`), FUSE-T with FSKit for the macOS part,
Python 3, and a GNU `timeout` on the host for `run-linux.sh`. The Linux part
uses its own cargo target volume (`slicefs-target-bench`) and removes it at
the end. Each script has `--help`.
