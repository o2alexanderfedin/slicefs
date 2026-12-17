# Power-loss test of `slicefs rehash`

This test cuts the power at each sync point of a rehash and checks the
store after the crash. It runs in a Linux Docker container. It answers
review item IN-04 of Phase 23: the unit tests stop the process, but they
do not drop the data that was written and not synced.

## What it checks

`slicefs rehash SRC DST` does not change the source store SRC. It writes a
copy with another hash into the new store DST. The test makes SRC, a copy
of one seeded store, on LazyFS, and the run writes DST on LazyFS too.

After each power loss, the script checks that:

- SRC did not change: the folders `pack/`, `snap/`, `name/` and `branch/`
  are byte-equal to the start, scrub is clean, the dry run counts the same
  objects of the old hash, and a mount gives the same files.
- DST is in one of three states: none (no store, or no header yet),
  unfinished (each open is refused with "is not done: run the same slicefs
  rehash command again"), or done (scrub is clean).

Then it runs the same command again and checks that DST is done: scrub is
clean, scrub verifies the same object count as a clean run, the header has
the target hash, `rehash-tmp` is gone, SRC is still byte-equal, and a mount
of DST gives the same files.

## Current result

On 2026-12-16, with the fix of #686, a full run had 121 crash points, and
all of them passed. Before that fix, 9 of 115 points failed in the copy,
after the values were copied (issue #686).

The count of points is not the same in each run. A pack in a new shard
folder adds one `fsync` of `pack/`, and the shard is random. Thus the point
"after the end" can fail when the reference run has one sync-type call less
than the run of that point.

The proof that a dead writer is dead is the boot id, the device and the
inode of its lock file. A LazyFS remount keeps the boot id, but it can give
the lock file another device number (seen once). Then the rerun has no
proof, and an open of the branch of the copy waits `expire`.

## How it works

The stores are on [LazyFS](https://github.com/dsrhaslab/lazyfs) (release
0.3.1, pinned by commit in the `Dockerfile`). LazyFS is a FUSE file system.
It keeps written data in its own cache until `fsync`. Its `clear-cache`
command drops all data that is not synced, as a power loss does.

A clean run under the shim `plshim.c` counts the sync-type calls of the
run (`fsync`, `fdatasync`, `rename`, `renameat`, `renameat2`). With N
calls, there are N + 1 crash points: one just before each call, and one
after the end. For each point, the script runs the command again with the shim. The
shim kills the process with SIGKILL just before its N-th sync-type call.
Then the script sends `lazyfs::clear-cache` (the power loss), mounts
LazyFS again, and checks both stores.

## How to run

```sh
scripts/power-loss/run.sh
```

It needs Docker with `/dev/fuse` (OrbStack or Docker Desktop on macOS). All
mounts are in the container. The first run builds the image and slicefs
(a few minutes). The exit code is 0 when all points pass, 1 when a point
fails, and 2 when the setup fails.

Variables: `PL_TO` (target hash, default `sha256`), `PL_ONLY=N` (one point),
`PL_DEADLINE` (time limit of the loop in seconds, default 900),
`PL_OUT=<dir>` (the crashed stores and the logs of failed points),
`SLICEFS_TARGET_VOL` (cargo target volume, default
`slicefs-powerloss-target`).

## What it does not cover

- Renames and other metadata changes (create, unlink, mkdir) are durable at
  once in LazyFS: it passes them to the disk below with no cache. Thus a
  rename that is lost because the directory was not synced is not tested,
  and a missing directory `fsync` cannot be found. (FUSE has no
  `fsyncdir` in LazyFS; the kernel then reports success.)
- Unsynced data is dropped whole. There are no torn writes (part of a write
  kept) and no reordered writes. LazyFS can inject these, but this test
  does not.
- The crash points are the sync-type calls of the process. A crash between
  two of them is the same as a crash at the next one, because the data in
  between is not synced; only the metadata changes in between differ (see
  the first item).
- One small store and one direction (`blake3-256` to `sha256`). No large
  store, and no crash during the rerun (one crash per point).
- No write log to replay: SRC is unmounted cleanly before the copy, so the
  recovery step of `rehash` writes nothing in SRC.
- `rename` calls that do not go through the C library (a raw system call)
  are not counted as points. The slicefs code uses the standard library,
  which calls the C library.
