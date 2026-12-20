# Quick start

This page shows how to make a store.

```console
$ slicefs store create ./store
created  store  hash blake3-256  chunk-profile 4/8/32  boundary-salt none
```

```console
$ slicefs mount --store ./store ./mnt
Workers: 4 (default)
Allocator: mmap threshold 131072 bytes (fixed)
Compression of new data: zstd level 3.
SliceFS mounted at ./mnt
...
SliceFS unmounted.
```

```console
$ mkdir data
$ seq 1 100000 > data/numbers.txt
$ cp data/numbers.txt data/copy.txt
$ cp -R data ./mnt/
$ ls ./mnt/data
copy.txt
numbers.txt
```

```console
$ slicefs unmount --store ./store ./mnt
Unmounted ./mnt
```

```console
$ slicefs stats ./store
SliceFS Store Statistics
========================
Logical bytes    : 1.12 MiB (1177790 bytes)
Unique content   : 575.09 KiB (588895 bytes) (each distinct file content once)
CAS bytes        : 68.23 KiB (69872 bytes) (3 packs)
File dedup ratio : 2.00x (logical / unique content; whole-file duplicates)
Overall ratio    : 16.86x (logical / CAS bytes; block dedup and format cost included)
Content sharing  : 0 unique, 1 shared by 2, 0 shared by 3+
Mounted          : no
Store format     : 11
Chunk profile    : 4/8/32 KiB
Feature flags    : incompat refs (needs SliceFS v2.5; known here)
                   incompat engine (needs SliceFS v2.5; known here)
Access           : read-write
```
