# sccache with its cache on SliceFS: measured facts

SliceFS under test: version 2.7.0, commit `5dde158a`. Compiled source: commit `7cc309de` of this repository. Start and end of the series (UTC, from the raw file): 2026-12-17T23:16:30Z to 2026-12-17T23:42:44Z.

A script writes this whole page: `scripts/bench/build-cache/make-report.py`
reads the raw output in `research_notes/sccache on SliceFS/raw/` and fills
the template `scripts/bench/build-cache/report-template.md`. The template
holds the text that does not change with the data. Code writes every number
and every table. This page gives facts only. It gives no recommendation.

## 1. What we measured

sccache (a compiler cache) keeps compiled Rust crates in a cache folder
(`SCCACHE_DIR`). We compared two locations for this folder:

- **A**: a plain folder on direct disk (APFS, the Apple File System).
- **B**: a folder on a SliceFS mount. The SliceFS store is on the same APFS
  volume.

Only `SCCACHE_DIR` is different between A and B. The cargo target folder
(`CARGO_TARGET_DIR`) is on direct disk in the two conditions. Issue #666 is
about a target folder on SliceFS.

There are two kinds of run:

- **Rebuild**: an empty target folder and an empty sccache cache. All crates
  compile, and sccache writes new entries into `SCCACHE_DIR`.
- **Build**: an empty target folder and the sccache cache that the rebuild of
  the same condition in the same round filled. Almost all crates are cache
  hits, thus sccache mostly reads entries from `SCCACHE_DIR`.

## 2. Setup

- The compiled source is this repository at the commit in the header line, in
  a separate detached worktree.
- The command is `cargo build --workspace` (debug profile) in each run, with
  `RUSTC_WRAPPER=sccache` and `CARGO_INCREMENTAL=0`. sccache does not cache a
  crate that cargo compiles in incremental mode. Without
  `CARGO_INCREMENTAL=0`, the crates of the workspace compile again in each run.
- The source path and the target path are the same in each run. Before each
  run, the script deletes the target folder.
- Each run has its own sccache server on its own port, with `SCCACHE_DIR` set.
  The server runs in the foreground under `/usr/bin/time -l`. Thus its CPU
  time includes the rustc processes that it starts. The runs do not use the
  default sccache server or the default cache folder of the user.
- B, rebuild: a new store and a new mount name. B, build: the script unmounts
  the store that the paired rebuild filled, and mounts it again. Thus the
  SliceFS daemon starts with no data in its memory.
- The order in a round is: rebuild A, rebuild B, build B, build A. The next
  round uses the opposite order: rebuild B, rebuild A, build A, build B.
- Before round 1, one warm-up build (without sccache, not timed) puts the
  source and the toolchain into the file cache of macOS.
- The SliceFS backend is FSKit (the file system kit of macOS) through FUSE-T
  (a FUSE implementation for macOS without a kernel extension).

- Toolchain: `rustc 1.95.0-nightly (9e79395f9 2026-02-10)`; sccache 0.20.1.
- Host: macOS 26.2, 32 CPUs (Intel(R) Xeon(R) W-3245 CPU @ 3.20GHz), 192 GiB RAM.
- FUSE-T packages: org.fuse-t.core.1.2.9 org.fuse-t.fskit.1.2.9 org.fuse-t.1.0.54; SliceFS backend: FSKit.
- The work dir file system: APFS.
- Warm-up build: 109 s, exit status 0 (without sccache; not a result).

## 3. Rebuild (empty cache: sccache writes)

How to read the tables: a cell is the median of the runs. The smallest and
the largest value are in brackets. "B / A" is the value of B divided by the
value of A of the same round. A ratio above 1 means that B has the larger
value.

| Measure | A: direct disk (4 runs) | B: SliceFS (4 runs) | B / A, same round |
|---|---|---|---|
| Wall time of `cargo build`, s | 124.5 [109.7-129.6] | 140.6 [111.3-160.5] | 1.11 [0.97-1.33] |
| CPU, total (cargo + sccache), s | 794 [764-812] | 811 [768-834] | 1.03 [0.97-1.05] |
| CPU of cargo and its child processes, s | 84 [82-87] | 86 [83-89] | - |
| CPU of the sccache server and its rustc, s | 709 [682-725] | 725 [685-745] | - |
| Cache hits | 0 | 0 | - |
| Cache misses | 296 | 296 | - |
| Requests that sccache does not cache | 61 | 61 | - |
| Cache read and write errors and timeouts | 0 | 0 | - |
| Files in `SCCACHE_DIR` after the run | 363 | 363 | - |
| Size of `SCCACHE_DIR`, `du` (on B: through the mount), MiB | 239 | 239 | - |
| Disk space used, MiB (A: `du` of `SCCACHE_DIR`; B: `du` of the store after the unmount) | 239 | 238 [238-238] | 0.99 [0.99-0.99] |
| CPU of the SliceFS daemon over its life, s | - | 14.8 [12.5-18.1] | - |
| Peak memory footprint of the SliceFS daemon, MiB | - | 130 [121-137] | - |
| CPU of the FUSE-T helpers during the build, s | - | 11.2 [10.2-16.1] | - |
| Unmount time after the run, s | - | 1.2 [0.9-1.5] | - |
| Load average of the host (1 min) at the start | 53.4 [44.3-79.8] | 50.6 [40.8-102.5] | - |

## 4. Build (filled cache: sccache reads)

| Measure | A: direct disk (4 runs) | B: SliceFS (4 runs) | B / A, same round |
|---|---|---|---|
| Wall time of `cargo build`, s | 38.1 [33.0-49.1] | 41.6 [34.3-55.7] | 1.11 [1.01-1.14] |
| CPU, total (cargo + sccache), s | 153 [149-170] | 155 [151-166] | 1.01 [0.98-1.02] |
| CPU of cargo and its child processes, s | 82 [80-89] | 84 [82-89] | - |
| CPU of the sccache server and its rustc, s | 71 [68-80] | 70 [69-76] | - |
| Cache hits | 296 | 296 | - |
| Cache misses | 0 | 0 | - |
| Requests that sccache does not cache | 61 | 61 | - |
| Cache read and write errors and timeouts | 0 | 0 | - |
| Files in `SCCACHE_DIR` after the run | 363 | 363 | - |
| Size of `SCCACHE_DIR`, `du` (on B: through the mount), MiB | 239 | 239 | - |
| Disk space used, MiB (A: `du` of `SCCACHE_DIR`; B: `du` of the store after the unmount) | 239 | 238 [238-238] | 0.99 [0.99-0.99] |
| CPU of the SliceFS daemon over its life, s | - | 8.7 [7.7-10.1] | - |
| Peak memory footprint of the SliceFS daemon, MiB | - | 36 [28-40] | - |
| CPU of the FUSE-T helpers during the build, s | - | 8.9 [8.2-9.9] | - |
| Unmount time after the run, s | - | 1.0 [0.9-1.2] | - |
| Load average of the host (1 min) at the start | 73.5 [43.1-84.0] | 58.7 [40.2-78.1] | - |

## 5. How to read the CPU and space rows

- "CPU of cargo and its child processes" is the user time plus the system time
  of `cargo build` and its child processes. cargo runs rustc itself for the
  requests that sccache does not cache. Examples are build scripts, proc
  macros (Rust macros that compile to a separate library), binaries and
  links. This part is almost the same in a rebuild and in a build.
- "CPU of the sccache server and its rustc" is the user time plus the system
  time of the sccache server and of the rustc processes that it starts. In a
  rebuild, this row holds the compile work. In a build, it holds the work of
  the cache hits.
- On B, "Disk space used" is the `du` size of the full store after the
  unmount. This size includes the write log of SliceFS.
- The CPU and the peak memory footprint of the SliceFS daemon are for the
  full life of the daemon: mount, the build, and unmount. Each B run has one
  daemon.
- The CPU of the FUSE-T helpers is the CPU of the `go-nfsv4` and
  `FskitSrvModule` processes of the mount, plus the CPU change of `fskitd`
  during the build. Other FSKit users of the host also add to `fskitd`.

## 6. All runs

| Round | Kind | Cond. | Wall, s | CPU total, s | Hits | Misses | Space, MiB | Daemon CPU, s | Daemon peak, MiB | Load |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | rebuild | A | 109.7 | 764 | 0 | 296 | 239 | - | - | 60.6 |
| 1 | rebuild | B | 111.3 | 768 | 0 | 296 | 238 | 12.5 | 133 | 48.6 |
| 1 | build | B | 34.3 | 151 | 296 | 0 | 238 | 7.7 | 35 | 40.2 |
| 1 | build | A | 34.0 | 151 | 296 | 0 | 239 | - | - | 43.1 |
| 2 | rebuild | B | 125.6 | 790 | 0 | 296 | 238 | 14.0 | 137 | 40.8 |
| 2 | rebuild | A | 129.6 | 812 | 0 | 296 | 239 | - | - | 46.2 |
| 2 | build | A | 33.0 | 149 | 296 | 0 | 239 | - | - | 71.2 |
| 2 | build | B | 37.5 | 152 | 296 | 0 | 238 | 8.2 | 40 | 54.4 |
| 3 | rebuild | A | 120.2 | 796 | 0 | 296 | 239 | - | - | 44.3 |
| 3 | rebuild | B | 160.5 | 834 | 0 | 296 | 238 | 15.7 | 121 | 52.6 |
| 3 | build | B | 55.7 | 166 | 296 | 0 | 238 | 10.1 | 28 | 63.0 |
| 3 | build | A | 49.1 | 170 | 296 | 0 | 239 | - | - | 75.8 |
| 4 | rebuild | B | 155.5 | 832 | 0 | 296 | 238 | 18.1 | 128 | 102.5 |
| 4 | rebuild | A | 128.8 | 791 | 0 | 296 | 239 | - | - | 79.8 |
| 4 | build | A | 42.3 | 156 | 296 | 0 | 239 | - | - | 84.0 |
| 4 | build | B | 45.7 | 157 | 296 | 0 | 238 | 9.1 | 36 | 78.1 |

Failed runs:

- None. All runs ended with the exit status 0.

## 7. Limits

- macOS cannot drop its file cache without `sudo`, and the script does not
  use `sudo`. Thus the bytes of a cache entry can come from the file cache,
  on A and on B. On B, the daemon starts cold for each run, but the pack
  files of the store can be in the file cache.
- Other work ran on the host during the series. The load of each run is in
  the tables.
- The load average of the host (1 min), one sample each 60 s over the series: median 68.2, range 40.8-144.1, 27 samples.
- The time between a rebuild and its paired build is not the same on A and
  on B, because the order changes in each round.
- The CPU rows do not include the CPU of the macOS kernel for the file
  system calls.
- The data is from one host, one source tree and one toolchain. The results
  for other projects can be different.

## 8. How to run it again

1. Build the SliceFS binary: `cargo build --release -p slicefs-cli`.
2. Run `scripts/bench/build-cache/run-macos.sh`. It writes
   `research_notes/sccache on SliceFS/raw/macos-raw.txt` and one statistics
   file of sccache for each run.
3. Run `python3 -I scripts/bench/build-cache/make-report.py` to write this
   page again. The command
   `python3 -I scripts/bench/build-cache/make-report.py --check` writes
   nothing. It exits with 1 if the page is not the same as its output.
