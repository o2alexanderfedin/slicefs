This is a patch release (a release with small changes and fixes). The store format does not change. This release reads and writes the stores of the release before it.

### New: `slicefs store create`

- `slicefs store create STORE` makes a new store. It writes only the store header: the new store has no branch and no tag. It takes `--hash`, `--chunk-profile` and `--boundary-salt`.
- It prints one line: `created` or `exists`, and then the settings that stay for the life of the store.
- You can run it again. On a store with the same settings, it prints `exists` and writes nothing. On a store with different settings, it fails with exit code 1. It names each setting that is different, and it writes nothing.
- See `docs/user/README.md`.

### Deprecated forms of `seed` and `import`

A later release removes these forms. This release still runs them, but it writes a `warning:` line on stderr. The output on stdout and the exit code do not change.

- `seed` or `import` makes a store when there is none. Run `slicefs store create STORE` first.
- `seed` or `import` runs without `--name`. Give `--name NAME`.
- `seed` without `--name` into a store with no branch and no tag makes the branch of this host. A later release makes a tag. Make a branch with `slicefs root create` or `slicefs root clone`.

The full list of the warning lines is in `docs/user/README.md`, in the section "Deprecated forms of seed and import". There is no option that stops the warnings.

### Fixes

- When you do a `seed` without `--name` again into a store with data, it makes nothing. A tag can have the same tree, or a branch whose last commit a seed made. Then the seed prints the ID of that root and writes `note: the tag N exists with the same tree; nothing was made` on stderr. Before, each repeat made one more tag. With `--name`, a seed of the same tree with a different name still makes a new tag.
- For a store of store format 10, the commands now give the message about an older format. This message names `docs/user/upgrade.md`. Before, the message was `damaged data: a tag`.

### Known limits

The known limits of the release before this one stay. The full list is in `docs/user/limits.md`.
