# Upgrade a store

This release reads and writes store format 10 only. There is no migration
tool.

A store of an older format is refused at open. The message names the format
number of the store and this page, and nothing in the store changes. Every
command does this: mount, stats, scrub, gc, seed and rehash.

## See the format of a store

- Read the first line of the file `FORMAT` in the store directory. It starts
  with `slicefs-store` and the number, for example `slicefs-store 9`.
- Or run `slicefs stats <store>` with the release that made the store and read
  the `Store format` row.

## What to do with an older store

Keep using the SliceFS release that made it, or move the files into a new
store:

1. Mount the old store with the release that made it.
2. Copy the files out of the mount to a normal directory, for example with
   `rsync -aHAX --numeric-ids /mnt/old/ /somewhere/copy/`.
3. Unmount the old store.
4. Make a new store with this release from that directory:
   `slicefs seed new-store /somewhere/copy`, then mount it.

The old store does not change. The commits, refs and pins of the old store
are not copied: the new store starts with one commit of the files.
