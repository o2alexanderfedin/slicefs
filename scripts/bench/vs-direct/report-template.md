# SliceFS and direct disk access: measured facts

<!-- generated:header -->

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

<!-- generated:summary -->

## 2. Where SliceFS is better, worse, or about equal

The lists use fixed rules. A time ratio above 1.10 is "worse", a time ratio
below 0.90 is "better", and a ratio from 0.90 to 1.10 is "about equal
(within noise)". For space, SliceFS is "better" when the store uses fewer
bytes than the direct files, and "worse" when it uses more. Each item gives
the median ratio, its range over the rounds, the throughput and the CPU.
For each "worse" item, it also gives the three largest steps of the profile
(section 3).

### 2.1 Better

<!-- generated:better -->

### 2.2 Worse

<!-- generated:worse -->

### 2.3 About equal (within noise)

<!-- generated:equal -->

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

<!-- generated:break-linux-cold_read-rand -->

<!-- generated:break-linux-cold_read-text -->

<!-- generated:break-linux-warm_read-rand -->

<!-- generated:break-linux-warm_read-text -->

<!-- generated:break-macos-cold_read-rand -->

<!-- generated:break-macos-cold_read-text -->

What a SliceFS read must do, and direct access does not (from the code):
for each FUSE READ request of 128 KiB, find the chunks in the file map, find
each chunk in the index, read the pack bytes (`pread`), check the BLAKE3 hash
of each chunk, decompress the chunks that zstd made smaller, and send the
reply through `/dev/fuse`. On Linux, a writable mount does not set
`FOPEN_KEEP_CACHE` when it opens a file, so the kernel drops the cached pages
of the file at each open. A warm read on such a mount then does all of
these steps again.

### 3.3 Writes of new data

<!-- generated:break-linux-cold_write-rand -->

<!-- generated:break-linux-cold_write-text -->

<!-- generated:break-macos-cold_write-rand -->

<!-- generated:break-macos-cold_write-text -->

What a SliceFS write of new data must do (from the code): receive each FUSE
WRITE request, write the data into the write log (WAL) before the reply,
cut the data into chunks (FastCDC), hash each chunk (BLAKE3), look up each
hash in the index, compress each new chunk (zstd), and append it to a pack
file. At the `fsync` of the client, the daemon syncs the write log. So each
new byte goes to disk twice: once in the write log, once in a pack.

### 3.4 Writes of duplicate data

<!-- generated:break-linux-warm_write-rand -->

<!-- generated:break-linux-warm_write-text -->

<!-- generated:break-macos-warm_write-rand -->

A write of duplicate data does the same steps up to the index lookup. The
index finds each chunk, so there is no compression and no pack append. The
write log still gets the full data.

### 3.5 Small files

<!-- generated:break-linux-tree_copy-tree -->

<!-- generated:break-linux-tree_cold_read-tree -->

<!-- generated:break-macos-tree_copy-tree -->

<!-- generated:break-macos-tree_cold_read-tree -->

### 3.6 System calls (Linux, `strace -f -c -w`)

Calls per MiB (or per file) of the SliceFS daemon over each operation, and
of the direct client (`direct_*` rows). The last column is the time in
`fsync` and `fdatasync` (wall time, summed over all threads).

<!-- generated:syscalls-linux -->

## 4. All rows

### 4.1 Linux

Throughput (median [range]), time ratio, CPU per unit (direct: the client;
SliceFS: the daemon plus the client), and the peak RSS of the daemon.

<!-- generated:detail-linux -->

CPU split, median [range]:

<!-- generated:cpu-linux -->

Space on disk (`du -sk`, the blocks in use):

<!-- generated:space-linux -->

Small files:

<!-- generated:tree-linux -->

### 4.2 macOS

The peak RSS on macOS is the "maximum resident set size" of
`/usr/bin/time -l` over the whole life of the daemon: one value for the
write mount and one for the read mount.

<!-- generated:detail-macos -->

CPU split, median [range]. "FUSE-T processes" is the CPU of `go-nfsv4` and
`FskitSrvModule` of the mount, plus the change of the shared `fskitd`
process.

<!-- generated:cpu-macos -->

<!-- generated:space-macos -->

<!-- generated:tree-macos -->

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

<!-- generated:noise -->

### 5.4 Run records

The commit, the OS and kernel, the CPU count, the Docker and FUSE-T
versions, the data hashes, the command lines and the host load samples.

<!-- generated:info-linux -->

<!-- generated:info-macos -->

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
