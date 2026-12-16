# Upgrade a store

This release reads and writes store format 11 only. There is no migration
tool.

Store format 11 is frozen. A later release reads a store of format 11 that
`v2.6.0` made, or converts it with a documented command. See
[Stability](../design/store-format.md#stability).

A store of an older format is refused at open. The message names the format
number of the store and this page, and nothing in the store changes. Every
command does this: mount, stats, scrub, gc, seed and rehash. A store of
format 10 gets this message:
`<store>: store format 10 is not supported: this SliceFS reads format 11, and no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).`
A format 10 store needs the copy steps in
[What to do with an older store](#what-to-do-with-an-older-store).

A store of a newer format is also refused:
`<store> was made by a newer SliceFS (store format <n>). This SliceFS reads store format 11 only.`

## See the format of a store

- Run `slicefs stats <store>` and read the `Store format` row. A store of
  format 10 or 11 keeps its format in the store engine (the tag
  `sys/format`). For a format 10 store, `stats` gives the message above,
  and the message names the number 10.
- A store of a format from before the store engine has a file `FORMAT` in
  the store directory. Its first line starts with `slicefs-store` and the
  number, for example `slicefs-store 9`. This release refuses such a
  directory, and the message names that number.

## Feature flags

A store of format 11 can also have feature flags. The `Feature flags` row of
`slicefs stats` shows them. Each flag has a class. The class tells what a release
that does not know the flag does:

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
4. Make a new store with this release, and copy that directory into it:
   `slicefs store create new-store`, then
   `slicefs seed new-store /somewhere/copy --name copy`, then mount it. Use
   a new path for `new-store`. The seed makes the tag `copy` with no parent,
   and a mount of a tag (`--root copy`) is read-only. For a writable mount,
   make a branch from the tag, and then mount the branch:
   `slicefs root clone new-store copy --name main`, then
   `slicefs mount --store new-store --root main MOUNTPOINT`.

The old store does not change. The commits, refs and pins of the old store
are not copied: the new store starts with one commit of the files.

`slicefs rehash` does not help here. It copies a store of format 11 to
another hash or another chunk profile, and it refuses an older store as
every command does.
