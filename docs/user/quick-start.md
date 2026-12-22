# Quick start

This page shows how to make a store, mount it, and copy files into it. Then it shows the dedup ratio and how to unmount the store. Each command on this page was run on Linux. The output on this page is the real output. A check in CI (continuous integration) runs the commands of this page again on Linux FUSE and compares the output.

## Before you start

- Install SliceFS: see [Install SliceFS](install.md).
- On macOS, SliceFS needs FUSE-T 1.2 or later with its FSKit backend. Enable FUSE-T in System Settings (see [Install SliceFS on macOS](install.md#macos)).
- Run the commands in an empty directory. All paths on this page are relative to that directory.

## Make a store

`slicefs store create` makes a new store in the directory `./store`. The command prints the settings of the store: the hash, the chunk profile and the boundary salt.

```console
$ slicefs store create ./store
created  store  hash blake3-256  chunk-profile 4/8/32  boundary-salt none
```

## Mount the store

Run the mount in a first terminal. The command stays in the foreground until the unmount. Run the subsequent commands in a second terminal, in the same directory.

The mount writes to the branch of this host (see [Words on these pages](README.md#words-on-these-pages)). If the directory `./mnt` is not there, the mount makes it.

```console
$ slicefs mount --store ./store ./mnt
Workers: 4 (default)
Allocator: mmap threshold 131072 bytes (fixed)
...
Compression of new data: zstd level 3.
...
SliceFS mounted at ./mnt
...
SliceFS unmounted.
```

The mount prints the last line after the unmount (see the section [Unmount](#unmount)).

## Copy files into the mount

In the second terminal, make two files with the same data. Then copy the files into the mount. The two files have the same data, thus the store keeps the data one time.

```console
$ mkdir data
$ seq 1 100000 > data/numbers.txt
$ cp data/numbers.txt data/copy.txt
$ cp -R data ./mnt/
$ ls ./mnt/data
copy.txt
numbers.txt
```

## Unmount

In the second terminal, unmount the store. With `--store`, the command waits until the mount does not use the store (see [Unmount](README.md#unmount-slicefs-unmount)). Then the mount in the first terminal prints `SliceFS unmounted.` and stops.

```console
$ slicefs unmount --store ./store ./mnt
Unmounted ./mnt
```

## See the dedup ratio

`slicefs stats` shows the numbers of the store (see [Look at a store](README.md#look-at-a-store-slicefs-stats)).

```console
$ slicefs stats ./store
SliceFS Store Statistics
========================
Logical bytes    : 1.12 MiB (1177790 bytes)
Unique content   : 575.09 KiB (588895 bytes) (each distinct file content once)
CAS bytes        : 68.80 KiB (70454 bytes) (4 packs)
File dedup ratio : 2.00x (logical / unique content; whole-file duplicates)
Overall ratio    : 16.72x (logical / CAS bytes; block dedup and format cost included)
Content sharing  : 0 unique, 1 shared by 2, 0 shared by 3+
Mounted          : no
Store format     : 11
Chunk profile    : 4/8/32 KiB
Feature flags    : incompat refs (needs SliceFS v2.5; known here)
                   incompat engine (needs SliceFS v2.5; known here)
Access           : read-write
```

- `File dedup ratio` is the logical bytes divided by the unique content. It counts only whole files with the same data. Here the value is 2.00x, because the two files are the same.
- `Overall ratio` is the logical bytes divided by the CAS bytes (the bytes of the content-addressed store). It includes all savings: the dedup of chunks and the compression of new data. Here the value is high, because the numbers compress well.

## Notes on the output

- The output on this page is from Linux.
- A line `...` stands for the lines that the mount prints with times and counts, for example the lines of the FUSE start. These lines change on each run.
- The count in `Workers: 4 (default)` is half the CPUs of the machine (1 to 8 on Linux, 1 to 4 on macOS). On a different run, the size in `CAS bytes` and the `Overall ratio` can be a little different.
- On macOS, the line `SliceFS mounted at ./mnt` also shows the backend and the FUSE-T version. On macOS and on a musl build of Linux, the `Allocator:` line is `Allocator: system default`.

## Next steps

- [SliceFS commands](commands.md): the help text of each command, for example [`slicefs mount`](commands.md#slicefs-mount) and [`slicefs stats`](commands.md#slicefs-stats).
- [Branches, tags and pins](roots.md): how to keep a state of your files as a tag, and how to mount it.
- [The user guide](README.md): the list of all pages.
