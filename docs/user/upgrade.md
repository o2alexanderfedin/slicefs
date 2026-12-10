# Upgrade a store

This release reads and writes store format 10 only. There is no migration
tool.

A store of an older format is refused at open. The message names the format
number of the store and this page, and nothing in the store changes. Every
command does this: mount, stats, scrub, gc, seed and rehash.

A store of a newer format is also refused:
`<store> was made by a newer SliceFS (store format <n>). This SliceFS reads store format 10 only.`

## See the format of a store

- Run `slicefs stats <store>` and read the `Store format` row. A store of
  format 10 keeps its format in the store engine (the tag `sys/format`).
- A store of an older format has a file `FORMAT` in the store directory. Its
  first line starts with `slicefs-store` and the number, for example
  `slicefs-store 9`. This release refuses such a directory, and the message
  names that number.

## Feature flags

A store of format 10 can also have feature flags. The `Feature flags` row of
`slicefs stats` shows them. Each flag has a class, and the class tells what a
release that does not know the flag does:

| Class | What a release that does not know the flag does |
|---|---|
| `incompat` | It refuses the store: `<store> uses the feature <name>, which needs SliceFS <release> or later. This SliceFS cannot open it.` |
| `ro_compat` | It opens the store read-only. A write is refused: `<store> uses the feature <name>, which needs SliceFS <release> or later to write. This SliceFS can only read it.` A mount of such a store is read-only. |
| `compat` | It opens the store as usual. |

## What to do with an older store

Use the SliceFS release that made it, or move the files into a new
store:

1. Mount the old store with the release that made it.
2. Copy the files out of the mount to a normal directory, for example with
   `rsync -aHAX /mnt/old/ /somewhere/copy/`.
3. Unmount the old store.
4. Make a new store with this release from that directory:
   `slicefs seed new-store /somewhere/copy`, then mount it. `new-store` must
   be a new path: `seed` does not write into a store that is there.

The old store does not change. The commits, refs and pins of the old store
are not copied: the new store starts with one commit of the files.

`slicefs rehash` does not help here. It copies a store of format 10 to
another hash or another chunk profile, and it refuses an older store as
every command does.
