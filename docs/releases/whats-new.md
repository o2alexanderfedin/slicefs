### Breaking changes

- The store format changed. There is no backward compatibility: old stores are not readable. This release cannot read a store of an older format. For example, it refuses a store of the tag before this release (store format 7). There is no migration tool. To keep the files of an old store, copy them out with the old release, then make a new store with `slicefs seed`. See `docs/user/upgrade.md`.
- The message of the refusal names the format of the store.
- `slicefs snapshot` and the snapshot options of `slicefs mount` are removed. Use tags: `slicefs root commit --snapshot` and `slicefs root clone --kind tag`.
- `slicefs rehash` does not change a store in place now. It writes a copy: `slicefs rehash SRC DST` with `--to` or `--chunk-profile`. SRC does not change.

### Remote store layout: packs and snapshot objects

- A pack is one storage object that holds many chunks. Each pack has the hash of its bytes as its key. A store writes it one time, at `pack/<h2>/<hex>`. A directory store and an S3 store use the same names.
- A file that is smaller than the minimum chunk size goes into a small pack of about 8 MiB. A chunk of 1 MiB or more gets a pack of its own. The other chunks and the tree nodes go into normal packs. In a test, 5,000 files of 2 KiB went into 3 pack objects.
- Each pack and each snapshot object is written with `If-None-Match: *` (a conditional write). Thus SliceFS never writes over an object that is there.
- A seed, a tag and `slicefs root commit --snapshot` write one snapshot object, at `snap/<h2>/<hex>`. It holds all tree nodes of the commit and a table of the place of each object (pack, offset and length).
- A commit of a branch names a list of its packs. The list is stored in pages, so a commit record stays small.
- A reader of a tag reads the tree from the snapshot object. It reads no pack table for this.
- The store has no reference counts now. `slicefs scrub` has no line for saturated counts.

### Seed into a store with data

- `slicefs seed` into a store with data makes a new root: a new tag with a snapshot object and no parent. It makes no branch, and it does not change the other refs. It prints the ID of the tag.
- `--name NAME` gives the name of the tag.
- `--dedup-from REF` gives a ref whose snapshot object the seed reads. The seed then does not store again the objects that are in the store. Give the option again for more refs, newest ref first.
- `--jobs N` sets the number of files that the seed reads and stores at the same time. The default is the number of CPUs, but not more than 8. The value of `N` does not change the root ID.
- A seed stores a symlink as a symlink. It keeps hard links, FIFOs (named pipes) and devices, and names that are not UTF-8. It does not store a socket, and it writes a note on stderr.

### Mount of a fixed commit

- `slicefs mount --root REF` of a tag or a pin is a read-only mount of one commit. It takes no store lock, and it writes only its hold lease (a record that tells collectors to keep the commit).
- The mount reads the metadata of the commit from the snapshot object of the commit. A small snapshot object is read whole with one GET (one read request) on S3. A large one is read in parts, with one GET for each part. A test on an S3 stub counted one snapshot GET at the open of a tag mount.
- The mount tells the kernel to keep attributes, names, directory lists and file data for 365 days. A second read, `stat` or `ls` then sends no request to the mount. A test checked this on Linux FUSE. It was not tested on macOS.

### Names at commit

- You can give the name of a root when you make it: `slicefs root create --name`, `slicefs root clone --name`, `slicefs seed --name` and `slicefs import --name`.
- You can also give the name only at the commit: `slicefs root commit --snapshot --name N` makes the tag `N` at the commit.
- A ref with no name has the text of its ID as its name.
- When a tag of the same tree has the name, `seed` and `import` are successful. They print the ID of that tag. When a different ref has the name, they fail and make no tag.

### Tar view, `slicefs import`, `slicefs root tar` and `mount --tar`

- `slicefs seed --tar-view` also stores the canonical tar of the tree (a tar view) and links it from the commit. The view holds the tar headers and the IDs of the file chunks, so no file data is stored two times. Two seeds of the same directory give the same tar bytes.
- `slicefs import STORE TARFILE` reads a tar archive (ustar, GNU or pax) in one pass. `-` reads stdin. It stores the tree as a new tag. With `--tar-view`, the view is the input archive byte for byte: its headers, its padding and its end blocks.
- `slicefs root tar STORE REF` writes the tar of the commit of a ref, to stdout or to `-o FILE`. When the commit has a tar view, it writes the bytes of the view. Else it makes the canonical tar of the tree. For the same tree, the two give the same bytes.
- `slicefs mount --root REF --tar` of a tag or a pin shows one read-only file, `NAME.tar`. Its bytes are the same as the bytes of `slicefs root tar`.
- See `docs/design/tar-view.md` and `docs/user/roots.md`.

### Engine fixes

- A fork or an adopt of a branch does not lose a pack to the collector. The collector reads the names again before it marks a pack for deletion.
- A read-only mount, `slicefs scrub` and `slicefs stats` of a store with an unknown `ro_compat` flag (a feature flag that lets an older release only read the store) now write a hold lease and no other data. Thus a collector on another machine keeps the data that they read.
- A daemon on a slow disk that still makes progress does not stop. Each request has one deadline of 120 s. The daemon stops only after 200 s with no progress.
- When the store is busy, a write, a `flush` or an `fsync` is parked on a retry thread. The request thread continues with other requests, also with `--workers 1`.
- A `--workers` value above 65536 is refused.

### GC (garbage collection) as a service and index memory

- The collector is a service of the library. A program that embeds SliceFS can set it, or it can use a collector that never deletes. The mount and `slicefs gc` use the same collector. Only the storage engine deletes packs.
- The engine index keeps its fences and its filters in a scratch file, and reads them through a page cache of 16 MiB. A test shows the same peak index memory at 20,000 and at 200,000 IDs.
- `docs/research/sharding.md` gives a decision for each sharding item of #230.

### Tests on virtual time

- The engine and the file system read time and wait through one clock, except a short list of places with a reason. Tests move a manual clock, so they do not wait for real time.
- A crash suite runs in the test process. Host A stops at a point that a seed selects. Host B takes over the branch, recovers it and runs GC. Then the suite checks the data. The CI (continuous integration) runs 18 seeds on each pull request on Linux and on macOS. The variable `SLICEFS_CRASH_SEED` runs one seed again.

### Release files

- The release has archives for Linux (glibc and static musl, x86_64 and aarch64) and a macOS universal binary. Each archive has the binary, the README, shell completions and man pages.
- `SHA256SUMS` covers all files. Each archive has a build provenance attestation (`gh attestation verify`).
- The release has a CycloneDX SBOM (software bill of materials), `SAFETY-REPORT.md` and the safety reports archive.
- The pipeline checks that the tag, `Cargo.toml` and `slicefs --version` agree. It stops when `cargo audit` finds a known advisory. It tests the shipped binaries and mounts a Linux binary before the upload.

### Earlier changes since the tag before this release

The tag before this release has no GitHub release. These changes came after that tag:

- Commits and refs: branches, tags, pins and temporary branches. The commands are `slicefs root` (`create`, `list`, `clone`, `keep`, `delete`, `log`, `commit`, `tar`) and `slicefs pin` (`add`, `list`, `rm`). See `docs/user/roots.md`.
- `slicefs root set` and `slicefs root unset` are refused: a store writes the properties of a ref one time, when it makes the ref.
- Mount options for refs: `--root REF`, `--commit HASH --temp` and `--read-only`.
- One storage engine with a directory backend and an S3 backend. Give `s3://BUCKET/PREFIX` and `--local-dir DIR`. The release binaries have the S3 feature. The S3 server must support conditional writes.
- A TOML configuration file (`--config FILE`) and `SLICEFS_*` variables. See `docs/user/config.md`.
- `slicefs scrub` names the files that a bad object damages. See `docs/user/scrub.md`.

### Known limits

- The store format can change until the format freeze ([#156](https://github.com/o2alexanderfedin/slicefs/issues/156)).
- [#547](https://github.com/o2alexanderfedin/slicefs/issues/547): the open of a mount on S3 reads the store header 5 times.
- [#555](https://github.com/o2alexanderfedin/slicefs/issues/555): a writable mount refuses a new name that is not UTF-8. A read of such a name works.
- [#557](https://github.com/o2alexanderfedin/slicefs/issues/557): a snapshot build keeps the list of all its packs in memory.
- [#566](https://github.com/o2alexanderfedin/slicefs/issues/566): each put makes a new zstd context. This uses most of the time of a seed, so `seed --jobs` gives only a small gain.
- [#569](https://github.com/o2alexanderfedin/slicefs/issues/569): the pack list of a collector round and the pack table of a reader grow with the number of packs.
- [#573](https://github.com/o2alexanderfedin/slicefs/issues/573): the page cache of a snapshot object drops the oldest page first. A page that each lookup uses can be read again: on S3, one more GET.
- [#443](https://github.com/o2alexanderfedin/slicefs/issues/443): on a branch mount, after `cp -a`, `fchmod` or `futimens` after a write, `stat` can show size 0 for a few seconds.
- [#422](https://github.com/o2alexanderfedin/slicefs/issues/422): when the store is busy, a release, a part of the replay of the write log and a commit do not try again.
- [#170](https://github.com/o2alexanderfedin/slicefs/issues/170): under a very heavy write load, a write can fail with `EIO`.
- [#516](https://github.com/o2alexanderfedin/slicefs/issues/516): after one pack with a table that does not read, each later `slicefs gc` fails. No command removes such a pack.
- [#533](https://github.com/o2alexanderfedin/slicefs/issues/533): a command that refuses a store for its format still makes an empty lock file in the store.
- [#513](https://github.com/o2alexanderfedin/slicefs/issues/513) and [#519](https://github.com/o2alexanderfedin/slicefs/issues/519): the pool benchmark shows slower writes than before in some cases.
- [#166](https://github.com/o2alexanderfedin/slicefs/issues/166): the default memory limits do not read the memory limit of a container.
- [#92](https://github.com/o2alexanderfedin/slicefs/issues/92): one mount per store at a time on one machine.
- [#191](https://github.com/o2alexanderfedin/slicefs/issues/191): the macOS binary is not signed.
- A seed keeps scratch files in the temporary folder of the system. Where that folder is in RAM, these files use RAM.

The full list of limits is in `docs/user/limits.md`.
