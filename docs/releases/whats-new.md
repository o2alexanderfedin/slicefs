This release reads and writes store format 11, the same format as `v2.6.0` and `v2.6.1`. It reads the stores of these releases with no conversion. The seed and import commands change in a way that breaks old scripts: see "Changed: `seed` and `import`".

### Store format 11 is frozen

- Store format 11 is frozen. Each later release reads a store of format 11 that `v2.6.0` made, or converts it with a documented command.
- There is no promise that a later release writes format 11. A later release can write a later format.
- The official `v2.6.0` release binary made a test store of format 11 one time. The repository keeps this store as a fixture (a fixed test store) in `crates/slicefs/tests/fixtures/store-v11`.
- Each PR (pull request) runs two checks of the fixture. A test reads each ref of the fixture in the test process. A Linux script mounts each ref read-only with FUSE and compares each file with its SHA-256 value. When a check fails, the reader must be fixed, not the fixture.
- See `docs/design/store-format.md`, section "Stability", and `docs/user/upgrade.md`.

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

### Reads: one read plan for each READ

- A FUSE READ request of a committed file now makes one read plan. The plan reads the near objects of one pack with one read into a pooled buffer (a buffer that SliceFS keeps and uses again).
- SliceFS checks the hash of an object where it lies in the buffer. It decompresses a compressed object directly into a pooled buffer. Each object that SliceFS reads from a pack is still checked.
- The reply to the kernel is a list of slices of these buffers (an iovec). SliceFS does not copy the data into one reply buffer.
- When a second READ comes to a file while the first READ is busy, the second READ uses a copy of the state of the first reader. It does not read the tree nodes again.
- The bytes of each reply are the same as before. The slicefs tests pass, the Linux FUSE smoke test with the check of the format-11 fixture passes, and a large copy on a macOS FUSE-T mount passes.
- Measured in Linux Docker, one run for each row, 256 MiB cold read: the system calls of the daemon went from 202.7 to 73.8 for each MiB (random data), and from 192.3 to 72.9 for each MiB (text). The target was about 24 to 32, and it is not met. The data copies went from 5 to 3.14 for each MiB (random data) and from 5 to 4.14 for each MiB (text). This release gives no time numbers for this change.

### Memory pools: the key `pools`

- A new configuration key `pools` (flag `--pools`, variable `SLICEFS_POOLS`) is `true` by default. With `true`, SliceFS keeps the zstd contexts (the work memory of the zstd compression) and the read buffers between requests and uses them again. SliceFS keeps a maximum of 16 idle zstd contexts of each kind, and a maximum of 2 MiB of idle read buffers.
- With `false`, SliceFS makes a new zstd context and a new read buffer for each use. Use `false` only to compare the speed. The two values write the same bytes to the store, and reads give the same bytes.
- At unmount, the daemon writes one more line, `pools:`, with the counts of the pools.
- See `docs/user/config.md`.

### macOS: more request workers by default

- On macOS, the default number of request workers is now half the CPUs, with a maximum of 4. Before, it was 1. Linux does not change: half the CPUs, with a maximum of 8.
- `--workers` (variable `SLICEFS_MOUNT_WORKERS`) still sets the number.

### PLACEHOLDER (Phase 55): decoded-chunk slot and cold-read numbers

PLACEHOLDER: replace or remove this section before the release. Phase 55 is not merged yet. It adds the decoded-chunk slot (a chunk that is larger than the request is decoded and checked one time, not one time for each READ) and the new cold-read numbers of `docs/research/io-performance.md`.

### Tests on virtual time

- The tests do not wait for a fixed real time now. Each test wait is on an event, a bounded poll, or a manual clock. The stress tests run on a manual clock.
- A CI (continuous integration) check fails on each fixed wait in a test. See `docs/design/clocks.md`.

### Known limits

The known limits of the release before this one stay. The full list is in `docs/user/limits.md`.
