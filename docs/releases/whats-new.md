This is a patch release (a release with small changes and fixes). The store format does not change. This release reads and writes the stores of the release before it.

### New: `slicefs store create`

- `slicefs store create STORE` makes a new store. It writes only the store header: the new store has no branch and no tag. It takes `--hash`, `--chunk-profile` and `--boundary-salt`.
- It prints one line: `created` or `exists`, and then the settings that stay for the life of the store.
- You can run it again. On a store with the same settings, it prints `exists` and writes nothing. On a store with different settings, it fails with exit code 1. It names each setting that is different, and it writes nothing.
- See `docs/user/README.md`.

### Changed: `seed` and `import`

This change breaks scripts that use the old forms. The v2.6.1 warnings are gone, because the old forms are refused now.

- `--name NAME` is necessary for `seed` and `import`. A command line with no `--name` is a usage error (exit code 2).
- `seed` and `import` refuse a path with no store, and make nothing there (no directory and no header): `slicefs seed error: no store at STORE; run slicefs store create STORE` (exit code 1). For `import`, the text starts with `slicefs import error:`.
- `seed` makes only a tag, and never a branch. The global option `--branch` has no effect on `seed`. Only `slicefs root create` and `slicefs root clone` make a branch.
- `--hash`, `--chunk-profile` and `--boundary-salt` are options of `slicefs store create` only. The hidden test option `--format-line` is also an option of `store create` only. `seed` and `import` use the settings of the store.
- You can run the same `seed` or `import` again. The result depends on the tag `NAME` and on the tree:

| Case | stdout | stderr | Exit code |
|---|---|---|---|
| The tag `NAME` has the same tree | `ID NAME` | `note: tag NAME exists with the same tree; nothing was made` | 0 |
| The tag `NAME` has another tree | nothing | `slicefs seed error: tag NAME is taken by another tree` | 1 |
| The tag `NAME` is deleted while the command runs | nothing | `slicefs seed error: the tag NAME was deleted while this command ran; nothing was made` | 1 |
| There is no tag `NAME`, and an older tag `OTHER` has the same tree | `ID NAME` of the new tag | `note: the tree is the same as tag OTHER` | 0 |

In the first three rows, the command writes nothing into the store. A repeat reads all of the source again and computes its tree, because it must know the tree.

What to change in a script:

```sh
slicefs store create STORE
slicefs seed STORE SOURCE_DIR --name NAME
slicefs root clone STORE NAME --name BRANCH
```

Give the store settings to `store create`, not to `seed`. Make a branch with `root clone` when a writable mount needs one. The full rules are in `docs/user/README.md`, in the section "Copy a directory tree into a store".

### Fixes

- For a store of store format 10, the commands now give the message about an older format. This message names `docs/user/upgrade.md`. Before, the message was `damaged data: a tag`.

### Known limits

The known limits of the release before this one stay. The full list is in `docs/user/limits.md`.
