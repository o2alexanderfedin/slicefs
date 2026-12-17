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
- Measured in Linux Docker, one run for each row, 256 MiB cold read: the system calls of the daemon went from 202.7 to 73.8 for each MiB (random data), and from 192.3 to 72.9 for each MiB (text). The target was about 24 to 32, and it is not met. The data copies went from 5 to 3.14 for each MiB (random data) and from 5 to 4.14 for each MiB (text). The speed numbers of the read plan and the slot together are in the next section.

### Memory pools: the key `pools`

- A new configuration key `pools` (flag `--pools`, variable `SLICEFS_POOLS`) is `true` by default. With `true`, SliceFS keeps the zstd contexts (the work memory of the zstd compression) and the read buffers between requests and uses them again. SliceFS keeps a maximum of 16 idle zstd contexts of each kind, and a maximum of 2 MiB of idle read buffers.
- With `false`, SliceFS makes a new zstd context and a new read buffer for each use. Use `false` only to compare the speed. The two values write the same bytes to the store, and reads give the same bytes.
- At unmount, the daemon writes one more line, `pools:`, with the counts of the pools.
- See `docs/user/config.md`.

### macOS: more request workers by default

- On macOS, the default number of request workers is now half the CPUs, with a maximum of 4. Before, it was 1. Linux does not change: half the CPUs, with a maximum of 8.
- `--workers` (variable `SLICEFS_MOUNT_WORKERS`) still sets the number.

### Reads: the decoded-chunk slot

- When a chunk is larger than a READ request, SliceFS fetches, decodes and checks the chunk one time. Then it keeps the chunk in the decoded-chunk slot for the next READ requests of the file. A chunk is one part of a file in the store.
- A file keeps its last 8 chunks. All files together keep a maximum of 64 MiB. SliceFS frees the slot of a file at the last close of the file.
- The slot works with `pools = true` and with `pools = false`.
- When two READ requests need the same chunk and the chunk is not in the slot, they share one fetch. Thus a READ can wait for the fetch of another READ, but only for a chunk that it also needs.
- The `pools:` line at unmount now also gives the hits and the misses of the slot.
- With the default chunk profile (4/8/32 KiB), the chunks are smaller than a READ of 128 KiB. Thus the gain of the slot is small with the default profile. The slot helps with large chunks, for example with `--chunk-profile 1024/4096/16384`.

Measured on Linux in Docker, read-only mount, `pools = true`, 3 rounds, files of 256 MiB, median of the rounds. The host was not quiet. Each SliceFS read had a direct read of the same file immediately before it. "Before" is the read path before the read plan of this release. "After" includes the read plan and the slot.

| Chunks | Data | Before | After |
|---|---|---|---|
| 16 MiB | random | 71 MiB/s, 15.8 ms/MiB | 537 MiB/s, 2.4 ms/MiB |
| 16 MiB | text | 34 MiB/s, 31.3 ms/MiB | 376 MiB/s, 4.2 ms/MiB |
| 4/8/32 KiB (default) | random | 594 MiB/s, 2.4 ms/MiB | 590 MiB/s, 2.3 ms/MiB |
| 4/8/32 KiB (default) | text | 399 MiB/s, 4.2 ms/MiB | 456 MiB/s, 3.5 ms/MiB |

- The ms/MiB value is the CPU time of the daemon for each MiB of data. The target was about 1 ms/MiB. It is not met.
- The MiB/s differences of the default profile are smaller than the noise between rounds (about 25%).
- All rows and the method are in `docs/research/io-performance.md`, section 8.2b.

### macOS: read memory and slot hits

- On macOS, the memory of the daemon grew with the size of the file that it read, because the allocator kept freed big blocks. Now the `slicefs` binary on macOS maps each block above 1152 KiB with `mmap`, and unmaps it when it frees the block. A read of 2 GiB now has a peak of 89 MiB (276 MiB before). A read of 4 GiB has a peak of 99 MiB.
- This `mmap` rule also applies to big blocks of the write path. Its effect on the write speed was not measured.
- On macOS, the hit rate of the slot went from 39% to 82%.

### Tests on virtual time

- The tests do not wait for a fixed real time now. Each test wait is on an event, a bounded poll, or a manual clock. The stress tests run on a manual clock.
- A CI (continuous integration) check fails on each fixed wait in a test. The check also finds a constant `recv_timeout`, a condvar wait, `park_timeout`, a tokio `timeout` on real time, and a loop that only the time ends. See `docs/design/clocks.md`.
- The stress tests on the manual clock took about 1.2 times as long as before, because they made more commits. Now each timed run sets its commit interval. One-file mode keeps the commit at each 250 ms, because there the requests wait for a commit. Measured as an interleaved A/B on one host (8 pairs): the stress binary takes the same time as before the manual clock (median pair ratio 0.976).
- The lock rows of the `lock-stats` build now use the clock of the store. In a test on a manual clock, the rows are in virtual time. Thus a test finds a lock that a thread holds across a pause, also in a release build.

### Fixes

- `slicefs rehash SRC DST`: after a crash at the end of the copy, the same command again did not always finish the copy. A power-loss test found this at 9 of 115 crash points (#686). Now the run closes the branch of the copy before it writes the done tag. A rerun into a done copy also removes what an older build left. The power-loss test passes at all 115 points.
- macOS: the allocator of the `slicefs` binary stops the process when an `munmap` call fails. Before, a debug build could panic in the free of a block. A release build did not have this problem. The code review of the allocator found no other problem. See `docs/design/unsafe-review.md`.

### Known limits

The known limits of the release before this one stay. The full list is in `docs/user/limits.md`.
