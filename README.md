# SliceFS

**A content-addressed, deduplicating POSIX filesystem in Rust — mountable via FUSE on macOS and Linux.**

SliceFS splits files into variable-sized content-addressed blocks, stores each unique block once, and presents the result as a full POSIX filesystem. Dedup is transparent: it's a daily-driver filesystem, not a backup format.

- **Content-addressable storage** in the `chunk-store` crate: FastCDC content-defined chunking (average 8 KiB; boundaries come from the data, so a byte inserted or removed only changes the chunks near it), self-describing object IDs (a hash tag + the full 256-bit digest, BLAKE3 by default), and append-only pack files. File content and metadata nodes are both stored this way (`docs/design/chunk-store.md`).
- **Full POSIX semantics** via [`fuser`](https://crates.io/crates/fuser) — FUSE-T on macOS, libfuse on Linux.
- **Crash-safe**: write log with crash replay, scrub, and online and offline GC (it deletes, compacts, or punches holes in pack files).
- **Commits and refs**: every commit is an immutable, content-addressed object. A branch is an engine branch, a tag is an engine tag, and a pin is a tag that can have an end time. `slicefs root` and `slicefs pin` make and remove branches, tags and pins, also on a mounted store ([docs/user/roots.md](docs/user/roots.md)). `slicefs mount --root <ref>` mounts a branch writable, or a tag or a pin read-only. How refs, writer leases, reader holds and local journals fit together: [docs/user/refs-overview.md](docs/user/refs-overview.md). How refs are stored: [docs/design/refs.md](docs/design/refs.md).
- **Compression**: zstd per object (dedup works on the original bytes, before compression). `slicefs mount --compression zstd[:LEVEL]|none` sets it for the new data of a mount. 8 Boost releases (1.80 to 1.87, as tars) in one store: 6,222 MiB of data in 891 MiB (6.99x).
- **Hash agility**: an object ID names its hash (a tag byte, then a 32-byte digest). The hashes are BLAKE3-256 (the default) and SHA-256 (`--hash sha256`). `slicefs mount --hash NAME` (or `seed --hash`) changes the hash of new objects and records it in the store; objects of the old hash stay readable and verifiable. `slicefs rehash --to <hash> [--chunk-profile MIN/AVG/MAX] <store> <new-store>` writes a copy of a whole store with another hash and/or chunk profile: the source is not changed, a crash is finished by running the same command again, and `--dry-run` only reads (`docs/design/chunk-store.md`).
- **Chunk profile**: `slicefs seed --chunk-profile 16/64/256 ./my-store DIR` fixes the FastCDC min/avg/max (KiB, powers of two, max at most 1024) of a new store; the default is 4/8/32. A `seed` or `mount` with another profile is refused (`docs/research/chunk-profiles.md`).

## Why SliceFS (compared with dedup in other file systems)

SliceFS is a normal mountable POSIX file system with transparent dedup, not a backup tool or an archive format. It runs on top of any existing file system on Linux and macOS: the store is a directory, with no kernel module, no own disk and no reformat.

| | SliceFS | Other file systems |
|---|---|---|
| Block boundaries | Content-defined (FastCDC, 4-32 KiB): after an insert, the boundaries move with the data, so duplicates are still found | ZFS dedup, VDO and similar use fixed-size blocks: one byte inserted near the start shifts all later blocks, so they no longer match |
| When dedup runs | Inline, at write, always | btrfs and XFS share data only for explicit copies (`cp --reflink`) or after an offline pass (for example `duperemove`); APFS shares only clones |
| RAM for dedup | The chunk index is on disk (sorted runs and Bloom filters): 2.2-3.3 bytes of RAM per object; a store of 100 million objects opens in 0.49 s | Classic ZFS dedup keeps its dedup table (DDT) in RAM, commonly cited at hundreds of bytes per block, so it is often not recommended (OpenZFS 2.3 "fast dedup" lowers the cost) |
| Compression | zstd per object, after dedup (dedup works on the original bytes) | Varies |
| Object IDs | Content addresses (BLAKE3-256 by default): the same block has the same ID in every store, for later sync and distributed use | Block pointers local to one pool or volume |

Example: 8 Boost releases (1.80 to 1.87, as tars), 6,222 MiB of data, take 891 MiB in one store (6.99x).

Best fit: many similar versions of data (source trees, build output, releases, archives), and machines where ZFS dedup costs too much RAM and reflink copies are not practical.

## Status and limits

- Status is preview: the store format can change until the format freeze (#156). This release opens only stores of format 10; see [docs/user/upgrade.md](docs/user/upgrade.md).
- `fsync` makes every earlier change durable, metadata included. The crash tests (50 rounds of `kill -9` and 50 rounds of container stop, Linux in Docker) pass. They do not test a power loss.
- A file can be at most 1 TiB (`EFBIG`). One mount per store at a time.
- SliceFS is a FUSE file system in user space. Each request has a cost, so it is slower than an in-kernel file system. Request workers: on Linux up to 8 by default, on macOS 1.
- It is not yet a good fit for databases or VM images with heavy random I/O.
- All guarantees, limits and known issues: [docs/user/limits.md](docs/user/limits.md).

Planning artifacts live in `.planning/` (PROJECT.md, ROADMAP.md, phase plans).

## Platforms

| Platform | Status | FUSE backend |
|----------|--------|--------------|
| macOS (Apple Silicon / Intel) | Supported | [FUSE-T](https://www.fuse-t.org/) 1.2.x with its FSKit backend (macOS 26+; enable FUSE-T in System Settings > General > Login Items & Extensions > File System Extensions) |
| Linux | Supported | libfuse (`fuse`, `libfuse-dev`) |
| Windows | Deferred (v2.x+) | — |

Windows is not supported yet.

## Repo layout

```
.
├── crates/
│   ├── slicefs-traits/        # Trait contracts (metadata, ContentHasher, Chunker, BlockStore, DedupIndex) + ObjectKey
│   ├── cas-local/             # Reference/test impls of the CAS traits (Blake3 hasher, fixed chunker, stores) — not used by the binary
│   ├── chunk-store/           # FastCDC + BLAKE3 objects in pack files: index, zstd, crash scan, GC
│   ├── prolly/                # Prolly trees of the metadata maps: node format, boundary rule, cursor, builder
│   ├── metadata/              # Inodes, directories, manifests, xattrs, WAL, segments, commits, refs on engine names, GC mark
│   └── slicefs-cli/           # `slicefs` binary — mount, unmount, seed, gc, rehash, stats, scrub, root
├── benchmarks/
├── .github/workflows/ci.yml   # CI: cargo test + pjdfstest (Linux), cargo test (macOS)
└── .planning/                 # Design docs, roadmap, phase artifacts
```

## Build

Requires Rust **1.95+** (edition 2024).

```sh
git clone https://github.com/o2alexanderfedin/slicefs.git
cd slicefs
cargo build --release
```

### Platform prerequisites

**macOS** — install `pkg-config` and [FUSE-T](https://www.fuse-t.org/) 1.2.x (tested with 1.2.9):

```sh
brew install pkg-config
brew install macos-fuse-t/cask/fuse-t
```

The build finds FUSE-T through the bundled `.pkgconfig/fuse.pc` shim (set in `.cargo/config.toml`); no extra environment is needed.

SliceFS builds against a patched copy of `fuser` in `vendor/fuser` (see `vendor/fuser/PATCHES.md`). Stock `fuser` 0.17 to 0.19 cannot mount on FUSE-T 1.2.x, and with older FUSE-T, `cp` into the mount hangs.

**Linux** — install libfuse:

```sh
sudo apt-get install libfuse-dev fuse
sudo modprobe fuse
```

## Quick start

```sh
# Create a store and seed it from an existing directory
slicefs seed ./my-store ~/Documents

# Mount the store
slicefs mount --store ./my-store /tmp/sfs   # creates /tmp/sfs if missing

# Use it like any filesystem
ls /tmp/sfs
cp file.bin /tmp/sfs/

# Inspect
slicefs stats ./my-store
slicefs root list ./my-store

# Unmount (returns when the daemon has exited and the store is free)
slicefs unmount /tmp/sfs
```

Run `slicefs --help` (and `slicefs <subcommand> --help`) for the full CLI.

### Dirty data (mount options)

Dirty data is written file data that is not stored yet. It is kept in memory. Four `slicefs mount` options control it:

| Option | Default | Meaning |
|---|---|---|
| `--dirty-budget <SIZE>` | `64M` | The most dirty data of all open files together. This is memory that the daemon may use for it. |
| `--dirty-limit <SIZE>` | `32M`, or `--dirty-budget` if that is less | The most dirty data of one file. It must not be above `--dirty-budget`. |
| `--dirty-idle <SECS>` | `5` | Store the dirty data of a file after this time with no write to it. |
| `--dirty-expire <SECS>` | `30` | Store dirty data that is this old. |

- SIZE is bytes, or a number with K, M or G. The units are 1024-based, so `64M` is 67108864 bytes. Each SIZE must be at least `4M`. There is no upper bound.
- SECS must be at least 1.
- A background flusher stores dirty data when a file is idle, when its data is old, or when the total is at half the budget or more.
- A writer over the budget waits up to 200 ms for the flusher. Then it writes, and stores part of its own file. The write does not fail. When the flusher cannot store data (for example, after a store error), the writer stops its wait after that flusher pass.
- A file that is written with no pause of 300 ms or more is kept under its limit by its own writer.
- `--dirty-limit` applies to a file that is changed in place (an overlay). A file that is written from start to end (a stream) can also hold writes that come out of order. These writes can use up to 64 MiB (a fixed window), whatever the limit is.
- With a `--dirty-budget` below 64M, a stream with out-of-order writes can become an overlay when the total reaches the budget. The file then does not go back to a stream.

### Metadata cache (mount option)

| Option | Default | Meaning |
|---|---|---|
| `--meta-cache-size <SIZE>` | `64M` | The byte cap of the cache of metadata tree nodes. This is memory that the daemon may use for it, beside `--dirty-budget`. |

- SIZE is bytes, or a number with K, M or G (1024-based). Any size above 0 is allowed, also below `4M`. A small cache makes metadata reads slower. It does not change any result.
- The daemon's memory for metadata and dirty data is about `--dirty-budget` plus `--meta-cache-size`, plus small fixed buffers.
- `--cache-size` is still accepted and has no effect.

### Request workers (mount option)

| Option | Default | Meaning |
|---|---|---|
| `--workers <N>` | Linux: half the CPUs, at least 1 and at most 8. macOS: 1. | Request worker threads. With 1, each request runs on the FUSE reader thread. |

- N must be at least 1. An explicit value above 8 is allowed.
- At start, the daemon prints the count: `Workers: <N> (set)` or `Workers: <N> (default)`.
- More workers help parallel reads of different files. In a Linux test with 16 clients on different files, reads with 4 workers were 2.7 times as fast as with 1 worker. Writes gain little after 2 workers (1.3 times with 4 workers).
- Each worker adds some memory. In the same test, the peak memory of the daemon was 124 MiB with 1 worker and 178 MiB with 8 workers. On Linux the daemon sets a fixed glibc mmap threshold (128 KiB) at start, so that freed memory goes back to the system. It prints `Allocator: mmap threshold 131072 bytes (fixed)`.
- On macOS the default stays 1 until a test shows a gain on FSKit.
- Request trace: set `SLICEFS_FUSE_TRACE=1` in the environment of `slicefs mount` to print one ENTRY line and one EXIT line on stderr for each request. It is a debug aid and is off by default (no value, or `0`). The lines slow every request, and with more than 1 worker the workers wait for each other at stderr.

## Test

```sh
cargo test --workspace
```

Linux users can also run the POSIX conformance suite (pjdfstest) — see `.github/workflows/ci.yml` for the exact recipe.

## Architecture (one paragraph)

The `slicefs` binary is built from `slicefs-traits`, `metadata`, `prolly`, and `chunk-store`. The FUSE layer (`fuser`) maps VFS operations onto `DictMetadataStore`, which keeps inodes, directories, file manifests, xattrs, and refcounts in five prolly trees (store format 9); none is held whole in RAM. On write, file bytes are cut into FastCDC chunks; each chunk is stored once, under its ID (the hash tag + BLAKE3-256 digest by default), in an append-only pack file, and a file is a manifest tree of chunk IDs. At a commit, the changed tree nodes of the metadata maps are stored in the same packs (each node is stored as one value of the chunk store, so a large map costs only its changed nodes), the active pack is synced once, and a `RootUpdate` is appended to the write log in the segment files. A crash replays the log after the last root. Each commit is a content-addressed object that names its tree root; the refs (branches, tags, pins) and the leases point at commits and decide what the collector keeps.

For deep detail, see `.planning/PROJECT.md` and the per-phase artifacts under `.planning/phases/`.

## License

SliceFS is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](./LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](./LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option. You may use, modify and distribute SliceFS, including in closed-source products and hosted services, with no copyleft or source-disclosure obligations. The Apache-2.0 option includes an express patent grant.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in SliceFS by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

## Contributors

See [CONTRIBUTORS.md](./CONTRIBUTORS.md).
