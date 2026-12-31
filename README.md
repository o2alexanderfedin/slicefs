# <img src="docs/assets/slicefs-logo.svg" alt="SliceFS" width="480">

SliceFS is a file system in Rust with deduplication: it stores each unique
piece of data one time. You mount it with FUSE (Filesystem in Userspace) on
Linux and macOS, and you use it as a normal POSIX file system.

To start, read the [user guide](docs/user/README.md). The [quick start](docs/user/quick-start.md) shows how to make a store, mount it and see the dedup ratio. It uses a small number of commands.

## What it does

- **Content-defined chunks.** SliceFS cuts file data into chunks with FastCDC (content-defined chunking).
  The data sets the chunk boundaries, so an insert changes only the chunks
  near it. The default chunk profile is 4/8/32 KiB (MIN/AVG/MAX). You set
  another profile when you make a store (`store create --chunk-profile`, MAX at most
  16384 KiB).
- **One hash for each store.** An object ID is a tag byte and a 32-byte
  digest. A store uses BLAKE3-256 (the default) or SHA-256 (`--hash sha256`).
  The hash and the chunk profile are fixed when the store is made.
  `slicefs rehash` writes a copy of a store with another hash or profile.
- **Pack store.** Objects go into append-only pack files, compressed with
  zstd (Zstandard; default `zstd:3`). File data and metadata are both objects. The
  metadata maps are prolly trees (probabilistic B-trees).
- **Write log.** With the default strategy `per-op`, each completed request
  goes into the write log at once. `fsync` syncs the log. After a crash, the
  next mount replays the log.
- **Branches, tags and pins.** Each commit is an immutable object. A branch
  is writable and has one writer at a time. A tag and a pin are read-only. A
  pin can have an end time. `slicefs root` and `slicefs pin` manage them,
  also on a mounted store.
- **Leases.** A writer holds a lease on its branch. Another writer of the
  same branch is refused while the lease is valid. A read-only mount holds
  its commit, so the collector keeps it.
- **Online GC (garbage collection).** `slicefs gc` runs beside mounts of this and of other
  machines. A mount can also run the collector itself (`--gc-interval`).
  `slicefs scrub` checks objects reachable from current refs.
- **Many writers.** Many machines can write to one store, each on its own
  branch. A store is a local directory, or an S3 bucket (Amazon S3 or a server
  that speaks S3) in a build with the `s3` feature.

## Built on SliceFS

- [slicecache](https://github.com/o2alexanderfedin/slicecache): a build cache
  with deduplication on the SliceFS chunk store. The machines share the cache
  directly with each other (peer-to-peer). S3 is optional.
- A distributed build delivery system with deduplication. It sends builds to
  many machines. It keeps and sends each unique piece of data one time.

## Status

- Store format 11 is frozen. Each later release reads a store of
  format 11 that `v2.6.0` made, or converts it with a documented command.
  See [Stability](docs/design/store-format.md#stability). This build reads and
  writes stores of format 11 only. For an older store, see
  [docs/user/upgrade.md](docs/user/upgrade.md).
- The newest release is v2.9.2. See [Releases](#releases).
- To install a release, see [docs/user/install.md](docs/user/install.md).
- A write or a truncate in a mount cannot make a file larger than 1 TiB.
  `slicefs seed` has no such limit.
- On one machine, the mounts of one store run in one store process (at
  most 64 mounts). A branch has one writable mount. A `--read-only` mount
  with no store process runs alone in its own process.
- SliceFS runs in user space, so each request costs more than in a kernel
  file system.
- For all guarantees and limits, see [docs/user/limits.md](docs/user/limits.md).

## Platforms

| Platform | FUSE | Notes |
|---|---|---|
| Linux | The `fuser` crate, which mounts through `fusermount3` or `fusermount` | Needs `/dev/fuse`. |
| macOS 26 or later | [FUSE-T](https://www.fuse-t.org/) 1.2 or later, FSKit backend only | Enable FUSE-T in System Settings > General > Login Items & Extensions > File System Extensions. |

Other platforms are not supported. SliceFS builds against a patched copy of
`fuser` 0.19.0 in `vendor/fuser` (see
[vendor/fuser/PATCHES.md](vendor/fuser/PATCHES.md)).

## Build

The repository has no pinned toolchain file. The crates use Rust edition
2021 or 2024. CI builds with Rust 1.101.0 on Linux (the Docker image of
`scripts/docker-linux-test/Dockerfile`).

Install the platform parts first:

```sh
# Linux (Debian or Ubuntu; the packages of the CI image)
sudo apt-get install libfuse-dev fuse pkg-config

# macOS
brew install pkg-config
brew install macos-fuse-t/cask/fuse-t
```

On macOS the build finds FUSE-T through `.pkgconfig/fuse.pc`
(`.cargo/config.toml` sets `PKG_CONFIG_PATH`).

Build the `slicefs` binary:

```sh
git clone https://github.com/o2alexanderfedin/slicefs.git
cd slicefs
cargo build --release -p slicefs-cli
# With S3 stores:
cargo build --release -p slicefs-cli --features s3
```

The binary is `target/release/slicefs`. Cargo features of `slicefs-cli`:

| Feature | Effect |
|---|---|
| `s3` | Adds the S3 backend (`s3://BUCKET/PREFIX` stores). Off by default: the default binary has no S3, TLS (Transport Layer Security) or async code. |
| `lock-stats` | Lock statistics, for tests and measurements. |
| `deadlock-detect` | The deadlock detector of `parking_lot`, for tests. |

## Quick start

The page [docs/user/quick-start.md](docs/user/quick-start.md) shows all steps and the real output of each command.

```sh
# With no --branch, the branch name is the host name; these examples use "main"
export SLICEFS_BRANCH=main

# Make a store (one time; a repeat prints "exists" and writes nothing)
slicefs store create ./store

# Copy a directory into it, as the tag "src-1"
slicefs seed ./store ./src --name src-1

# Make the branch "main" from the tag (a mount writes a branch)
slicefs root clone ./store src-1 --name main

# Mount it (the command stays in the foreground; it makes ./mnt if needed)
slicefs mount --store ./store ./mnt &

# When the mount is ready:
ls ./mnt
cp file.bin ./mnt/

# Unmount (returns when the daemon has stopped and the store is free)
slicefs unmount ./mnt --store ./store
```

`seed` makes only a tag, and never a branch. A repeat of the same seed writes
nothing. A seed into a path with no store is refused. For the rules and the
texts, see
[docs/user/README.md](docs/user/README.md#copy-a-directory-tree-into-a-store-slicefs-seed).

SIGTERM, SIGINT or SIGHUP request a clean stop (see the [busy-mount caveat](docs/user/config.md#the-keys)). At start, the mount
prints its worker count, for example `Workers: 4 (default)`.

## Commands

For each command and each option, see [docs/user/commands.md](docs/user/commands.md). A check in CI keeps that page the same as the `--help` output.

| Command | What it does |
|---|---|
| `slicefs mount --store STORE MOUNTPOINT` | Mount a store. `--root REF` mounts a branch writable, or a tag or a pin read-only. `--read-only` follows a branch that another machine writes. `--commit HASH --temp` mounts a commit through a temporary branch. |
| `slicefs unmount MOUNTPOINT [--store STORE]` | Unmount. With `--store`, wait until no mount uses the store. |
| `slicefs store create STORE` | Make a new store (`--hash`, `--chunk-profile`, `--boundary-salt`). Prints `created` or `exists` and the settings. A store with different settings is refused. |
| `slicefs seed STORE SOURCE_DIR --name NAME` | Copy a directory tree into a store that `store create` made, as the tag `NAME`. A repeat with the same name and the same tree writes nothing (exit code 0). The same name with another tree is refused (exit code 1). |
| `slicefs import STORE INPUT --name NAME` | Put a tar archive into a store that `store create` made, as the tag `NAME`. The rules of a repeat are the same as for `seed`. |
| `slicefs stats STORE` | Show sizes, deduplication ratios, the store format and the chunk profile. |
| `slicefs scrub STORE` | Check objects reachable from current refs and list affected files. Exit status 0 when no damage is found in that scope, 1 on damage. |
| `slicefs gc STORE` | Delete ended pins and temporary branches, then free the packs that no ref and no lease reaches. |
| `slicefs rehash [--to HASH] [--chunk-profile P] SRC DST` | Write a copy of a store with another hash or chunk profile. `--dry-run` writes nothing. |
| `slicefs root list\|create\|clone\|keep\|delete\|log\|commit STORE ...` | Manage branches and tags. `root commit --snapshot` also makes a tag. |
| `slicefs pin add\|list\|rm STORE ...` | Manage pins. `pin add --ttl 7d` sets an end time (TTL, time to live). |

Global options: `--branch NAME` (default: the host name), `--local-dir DIR`
(the place of the write log), `--json`, `--config FILE`, and the `--s3-*`
options. Run `slicefs <command> --help` for all options.

Example of refs (output of a real run, IDs shortened by the tool):

```sh
$ slicefs root commit ./store -m "first" --snapshot --name v1
note: ref 01a2623b-2fe2-7cd2-89b9-7e96925ad39f has no change since commit 1eabc4245b94eb92ca838db74027d00762a763f4a94b6f483ae424d00f5acff138; the message is not stored
1eabc4245b94eb92ca838db74027d00762a763f4a94b6f483ae424d00f5acff138
01a2623b-3169-7b3f-ac6c-6deed70f3fa8
$ slicefs pin add ./store --ref v1 --name keep-v1 --ttl 7d
01a2623b-3287-7caf-b69f-fafff6e7b008
$ slicefs root clone ./store v1 --name dev
01a2623b-338e-7a46-a883-4bcc64f7b2eb
$ slicefs root list ./store
ID          KIND    NAME     TARGET        PARENT        CREATED               EXPIRES               WRITER  FLAGS  MOUNT  PROPS
01a2623b2   branch  main     abc4245b94eb  -             2026-12-10T23:12:55Z  -                     -       -      -      -
01a2623b31  tag     v1       abc4245b94eb  01a2623b2fe2  2026-12-10T23:12:56Z  -                     -       -      -      -
01a2623b32  pin     keep-v1  abc4245b94eb  01a2623b3169  2026-12-10T23:12:56Z  2026-12-17T23:12:56Z  -       -      -      -
01a2623b33  branch  dev      abc4245b94eb  01a2623b3169  2026-12-10T23:12:56Z  -                     -       -      -      -
$ slicefs gc ./store
expiry: no ended ref
gc: freed 0 packs, 0 bytes; copied 0 bytes; expired 0; names freed 0; damaged 0; missing 0; skipped 0
store disk usage: before 908381 bytes (2 packs), after 908381 bytes (2 packs)
```

To mount the tag `v1` read-only: `slicefs mount --store ./store --root v1 ./mnt-v1`.

## Main mount options

| Option | Default | Function |
|---|---|---|
| `--workers N` | Half the CPUs, at least 1. At most 8 on Linux, at most 4 on macOS. | Request worker threads. An explicit value can be up to 65536. |
| `--wal-strategy S` | `per-op` | `per-op`, `flush-on-fsync`, `periodic` or `no-wal`. |
| `--commit-interval SECS` | `30` | Commit every SECS seconds when something changed (0: only at unmount). |
| `--gc-interval SECS` | `0` (off) | Run the collector in the mount every SECS seconds. |
| `--compression SPEC` | `zstd:3` | `zstd`, `zstd:LEVEL` (1-22) or `none`. `none` gives the default zstd level. |
| `--meta-cache-size SIZE` | `64M` | The maximum size in bytes of the cache of metadata nodes. |

### Dirty data (mount options)

Dirty data is file data that is written and not stored yet. It is kept in
memory.

| Option | Default | Function |
|---|---|---|
| `--dirty-budget SIZE` | `64M` | The maximum dirty data of all open files together. |
| `--dirty-limit SIZE` | `32M`, or the budget if less | The maximum dirty data of one file. It must not be more than `--dirty-budget`. |
| `--dirty-idle SECS` | `5` | Store the dirty data of a file after SECS seconds with no write to it. |
| `--dirty-expire SECS` | `30` | Store dirty data that is SECS seconds old. |

SIZE is bytes, or a number with K, M or G (1024-based). Each dirty SIZE must
be at least `4M`. SECS must be at least 1.

Each option in these tables also has a `SLICEFS_MOUNT_*` variable and a key in the
`--config` file. See [docs/user/config.md](docs/user/config.md).

## Storage backends

- **Local directory** (the default): the store is a directory. Keep the
  write log on a local file system (`--local-dir`, default `local` in the
  store).
- **S3** (`--features s3`): the store is `s3://BUCKET/PREFIX`. It needs
  `--local-dir`. The login is the standard AWS chain; other S3 servers use
  `--s3-endpoint` and `--s3-path-style`.

The `slicefs-store` binary (crate `storage-cli`) puts directories and files
into a shared store under a name and gets them back, on a directory or on S3.

More: [docs/design/storage-backends.md](docs/design/storage-backends.md).

## Tests and CI (continuous integration)

```sh
cargo test --workspace
```

The FUSE tests for Linux run in Docker. They also run on macOS with a Docker VM (virtual machine):

```sh
scripts/docker-linux-test/run.sh all         # unit tests and FUSE smoke tests
scripts/docker-linux-test/run.sh pjdfstest   # POSIX conformance
```

| Workflow | When | What |
|---|---|---|
| `ci.yml` | Push and pull request to `main` and `develop` | Linux in Docker: tests, FUSE smoke, live checks, pjdfstest. macOS: `cargo test --workspace`, a build with `--features s3`. Self-tests of the release scripts. |
| `crash.yml` | Push to `main` or `ci/**`, on a schedule, by hand | Crash tests on a live mount: 50 rounds of `kill -9` and 50 rounds of container stop. A soak by hand. |
| `safety.yml` | From `release.yml`, by hand, on a schedule | loom models, Miri, TSan (ThreadSanitizer), deadlock detection, Kani, coverage and Clippy. |
| `fuse-t-smoke.yml` | Pull requests that change the FUSE code | A real FUSE-T mount on macOS. |
| `macos-mounts.yml` | Push to `main` or `ci/**`, by hand | Long FUSE-T mount tests on macOS. |
| `storage-s3.yml` | Push to `main`, by hand | The S3 backend on S3 servers in Docker, and a two-machine test. |
| `brew-install.yml` | Pull requests to `main` and `develop` that change the formula files, by hand | Installs a formula of stub archives from a local tap. When `Formula/slicefs.rb` exists, it also taps the repository by its full URL (or the checkout) and installs the formula. |

## Releases

The newest release is v2.9.2. Its files are on the
[release page](https://github.com/o2alexanderfedin/slicefs/releases/tag/v2.9.2).
Release v2.6.0 was the first published release with binaries.
You can also build from source (see [Build](#build)).

`release.yml` makes the release files: four Linux archives, four Linux
packages (`.deb` and `.rpm`, x86_64 and aarch64), one universal macOS
archive, the SBOM, the safety report and `SHA256SUMS`. It runs by hand, as a
dry run (the default) or as a release from `main`. A dry run makes no
release, no draft and no tag. See
[docs/design/release-pipeline.md](docs/design/release-pipeline.md).

A release run also pushes the Docker image `ghcr.io/o2alexanderfedin/slicefs`,
which is not a release file. To install a release, see
[docs/user/install.md](docs/user/install.md).

On Linux, use the glibc archives, `linux-x86_64-gnu` and `linux-aarch64-gnu`.
They need glibc 2.34 or later. Use the musl archives only on Alpine or on a
host with an older glibc. The musl build is slower: with 2 workers, it reads
at about 0.16 of the glibc speed, and random checks and metadata operations
run at about half of the glibc speed. Writes run at about the same speed.
(Measured on x86_64 in Docker on one host, 3 rounds.)

## Repository layout

```
crates/
  slicefs-cli/     the `slicefs` binary: flags, config file, commands
  slicefs/         the file system as a library: mount, commands, backends
  metadata/        inodes, directories, manifests, write log, commits, refs
  prolly/          prolly trees of the metadata maps
  chunk-store/     FastCDC chunks and per-store hashes over the engine
  object-core/     object IDs, hashers, chunk profile
  storage-engine/  the store that many writers share: tags, branches, leases, collector
  storage/         storage traits, local and in-memory backends
  storage-s3/      the S3 backend
  storage-cli/     the `slicefs-store` binary
  slicefs-traits/  metadata traits and the object key
benchmarks/        chunk and prolly benchmarks, fio jobs
scripts/           Docker tests, crash tests, safety and release scripts
vendor/fuser/      the patched fuser
docs/              user, design and research pages
```

## Documentation

User pages:

- [docs/user/README.md](docs/user/README.md): the index of the user pages; store create, seed, mount, unmount, stats, rehash, S3 stores and exit codes
- [docs/user/install.md](docs/user/install.md): install SliceFS (Homebrew, packages, Docker image, archives)
- [docs/user/quick-start.md](docs/user/quick-start.md): the first steps: make a store, mount it, copy files, see the dedup ratio, unmount
- [docs/user/commands.md](docs/user/commands.md): each command and option (the `--help` text)
- [docs/user/roots.md](docs/user/roots.md): branches, tags and pins
- [docs/user/refs-overview.md](docs/user/refs-overview.md): refs, leases, holds and journals
- [docs/user/config.md](docs/user/config.md): flags, variables and the config file
- [docs/user/limits.md](docs/user/limits.md): status, crash guarantees and limits
- [docs/user/scrub.md](docs/user/scrub.md): check a store
- [docs/user/upgrade.md](docs/user/upgrade.md): upgrade a store
- [docs/user/machine-id.md](docs/user/machine-id.md): the machine id
- [docs/user/troubleshooting.md](docs/user/troubleshooting.md): the messages of SliceFS and what to do
- [docs/user/reporting-bugs.md](docs/user/reporting-bugs.md): how to report a bug: `slicefs report`, the mount messages, what not to paste

Design pages:

- [docs/design/chunk-store.md](docs/design/chunk-store.md): chunks and object IDs
- [docs/design/metadata-maps.md](docs/design/metadata-maps.md): metadata maps
- [docs/design/write-log.md](docs/design/write-log.md): write log, replay, crash tests
- [docs/design/refs.md](docs/design/refs.md): how refs are stored
- [docs/design/storage-many-writers.md](docs/design/storage-many-writers.md): many writers in one store
- [docs/design/storage-backends.md](docs/design/storage-backends.md): storage backends
- [docs/design/store-format.md](docs/design/store-format.md): store header and format policy
- [docs/design/store-index.md](docs/design/store-index.md): the store index, which lets a branch open skip the pack tables
- [docs/design/limits.md](docs/design/limits.md): limits of a store
- [docs/design/composition-root.md](docs/design/composition-root.md): the composition root

Research notes are in [docs/research/](docs/research/).
Measured customer workflows and reproducible comparisons are in [real-world workload benchmarks](docs/research/real-workload-benchmarks.md).

## Report a bug

To report a bug, run `slicefs report <store>`. Then open an issue with the bug report form. [docs/user/reporting-bugs.md](docs/user/reporting-bugs.md) tells you which facts to collect and what not to paste.

## License

SliceFS is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](./LICENSE-APACHE) or <https://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](./LICENSE-MIT) or <https://opensource.org/licenses/MIT>)

at your option. You may use, modify and distribute SliceFS, including in closed-source products and hosted services, with no copyleft or source-disclosure obligations. The Apache-2.0 option includes an express patent grant.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in SliceFS by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

## Contributors

See [CONTRIBUTORS.md](./CONTRIBUTORS.md).
