# Power-loss test of `slicefs rehash`

This test cuts the power at each sync point of a rehash and checks the
store after the crash. It runs in a Linux Docker container. It answers
review item IN-04 of Phase 23: the unit tests stop the process, but they
do not drop the data that was written and not synced.

## Status: the script does not run now

The script was written for the old `slicefs rehash`. That command changed
the store in place. The current `slicefs rehash` does not change the source
store. It writes a copy with another hash into a new store, and it needs
the path of that new store. The script does not give that path. Thus the
script stops in its setup step, before the first crash point. Also, the
script reads a `FORMAT` file and a `segments` folder. A store has neither
now. Issue #586 tracks the port of the test to the copy model (`rehash`
writes a new store and does not change the source).

## How it works

The store is on [LazyFS](https://github.com/dsrhaslab/lazyfs) (release
0.3.1, pinned by commit in the `Dockerfile`). LazyFS is a FUSE file system.
It keeps written data in its own cache until `fsync`. Its `clear-cache`
command drops all data that is not synced, as a power loss does.

A clean run under the shim `plshim.c` counts the sync-type calls of the
run (`fsync`, `fdatasync`, `rename`, `renameat`, `renameat2`). With N
calls, there are N + 1 crash points: one just before each call, and one
after the end. For each point, the script runs the command again with the shim. The
shim kills the process with SIGKILL just before its N-th sync-type call.
Then the script sends `lazyfs::clear-cache` (the power loss), mounts
LazyFS again, and checks the store.

## How to run

```sh
scripts/power-loss/run.sh
```

It needs Docker with `/dev/fuse` (OrbStack or Docker Desktop on macOS). All
mounts are in the container. The first run builds the image and slicefs
(a few minutes). Then the run stops in the setup step (see "Status"
above), with the exit code 2.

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
- `rename` calls that do not go through the C library (a raw system call)
  are not counted as points. The slicefs code uses the standard library,
  which calls the C library.
