# Upgrade a store

This release reads and writes store format 9 only.

A store made by SliceFS v2.3.0 is store format 7. A store of format 8 is
also older than this release. This release does not open a store of format 7
or 8. It prints a message that names this page (format 7) or the format
number (format 8) and changes nothing in the store. Every command does this:
mount, stats, scrub, gc, seed and rehash.

## See the format of a store

- Read the first line of the file `FORMAT` in the store directory. It starts
  with `slicefs-store 7`, `slicefs-store 8` or `slicefs-store 9`.
- Or run `slicefs stats <store>` with v2.3.0 and read the `Store format` row.

## What to do with a format 7 or 8 store

Keep using the SliceFS release that made it, or copy its files into a new
format 9 store with the steps below. The steps name the v2.3.0 binary and a
format 7 store; for a store of format 8, use the build that made it. The
old store does not change. Both mounts run on the same host. These steps were tested on Linux (in Docker, with
`scripts/docker-linux-test/run.sh upgrade`); they were not tested on macOS.

You need two `slicefs` binaries:

- `slicefs-old`: SliceFS v2.3.0. Build it from the tag in a separate
  checkout: `git clone https://github.com/o2alexanderfedin/slicefs slicefs-old`,
  `cd slicefs-old`, `git checkout v2.3.0`, `cargo build --release -p slicefs-cli`.
  The binary is `slicefs-old/target/release/slicefs`.
- `slicefs`: this release.

You also need `rsync` (3.x, for `-A` and `-X`). On macOS, `brew install rsync`.

### Copy the live tree

1. Unmount the old store if it is mounted.
2. Mount the old store with v2.3.0:
   `slicefs-old mount /mnt/old --store old-store &`
3. Make a new, empty store with this release, and mount it:
   `mkdir empty && slicefs seed new-store empty`, then
   `slicefs mount /mnt/new --store new-store &`
4. Copy the files, with hard links, ACLs and xattrs:
   `rsync -aHAX --numeric-ids /mnt/old/ /mnt/new/`
5. Unmount both: `slicefs-old unmount /mnt/old` and `slicefs unmount /mnt/new`.
6. Check the new store: `slicefs scrub new-store` must exit 0. Compare the
   trees if you want: mount both again and run
   `diff -r /mnt/old /mnt/new`.

The snapshots of the old store are not copied. This release has no
snapshots: its store keeps commits and refs, and `slicefs root` and `slicefs pin` make
and remove them.
