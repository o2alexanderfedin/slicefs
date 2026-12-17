# sccache with its cache on SliceFS: measured facts

<!-- generated:header -->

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

<!-- generated:setup -->

## 3. Rebuild (empty cache: sccache writes)

How to read the tables: a cell is the median of the runs. The smallest and
the largest value are in brackets. "B / A" is the value of B divided by the
value of A of the same round. A ratio above 1 means that B has the larger
value.

<!-- generated:rebuild -->

## 4. Build (filled cache: sccache reads)

<!-- generated:build -->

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

<!-- generated:runs -->

Failed runs:

<!-- generated:fails -->

## 7. Limits

- macOS cannot drop its file cache without `sudo`, and the script does not
  use `sudo`. Thus the bytes of a cache entry can come from the file cache,
  on A and on B. On B, the daemon starts cold for each run, but the pack
  files of the store can be in the file cache.
- Other work ran on the host during the series. The load of each run is in
  the tables.
<!-- generated:load -->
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
