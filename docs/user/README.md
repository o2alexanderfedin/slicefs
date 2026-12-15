# SliceFS user guide

This page lists the pages of the user guide. It also tells you how to make a store, mount it, unmount it, and look at it. Run `slicefs --help` and `slicefs <command> --help` for the full list of options.

## The pages

| Page | What it tells you |
|---|---|
| [Install SliceFS](install.md) | Install SliceFS with Homebrew, a `.deb` or `.rpm` package, the Docker image or an archive, and verify the release files. |
| This page | Make a store (`store create`), copy a directory tree into it (`seed`), store a tar archive (`import`), `mount`, `unmount`, `stats`, `rehash`, and S3 stores. |
| [Branches, tags and pins](roots.md) | The `slicefs root` and `slicefs pin` commands, `slicefs root tar`, a mount of a ref, `slicefs gc` and the expiry of refs. |
| [Refs, leases, holds and journals](refs-overview.md) | How writer leases, reader holds and local journals keep data safe. |
| [Check a store with scrub](scrub.md) | `slicefs scrub` and what to do after it finds damage. |
| [Configuration](config.md) | The configuration file, the `SLICEFS_*` variables and which value wins. |
| [The machine id](machine-id.md) | When a mount needs a machine id, and how to set one. |
| [Status, crash guarantees and limits](limits.md) | What SliceFS promises, the limits, the platforms and the known issues. |
| [Upgrade a store](upgrade.md) | The store format that this release reads, and what to do with an older store. |

## Words on these pages

- A **store** is the place that keeps the data: a directory, or `s3://BUCKET/PREFIX` (see [S3 stores](#s3-stores)).
- A **branch** is a name for a line of commits. A mount writes one branch. Without the global option `--branch NAME`, a command uses the **branch of this host**. Its name is the host name in lower case, with `-` in place of each character other than `a-z`, `0-9`, `.`, `_` and `-` (for example `my-host.local`).
- A **commit** is a fixed state of all the files of a branch.

## Make a store: `slicefs store create`

```text
slicefs store create [OPTIONS] <STORE>
```

`store create` makes a new store. It writes only the store header: the new store has no branch and no tag. Run it one time before the first `seed`, `import` or `mount`. `STORE` is a new path, an empty directory, or `s3://BUCKET/PREFIX`.

The store gets three settings. These settings are fixed for the life of the store:

- `--hash NAME` sets the hash of the object IDs: `blake3-256` (the default) or `sha256`.
- `--chunk-profile MIN/AVG/MAX` sets the FastCDC chunk sizes (the sizes of the content-defined chunks) in KiB. Each value is a power of two, and `MAX` is at most 16384 (16 MiB). The default is `4/8/32`.
- `--boundary-salt random|HEX` sets a salt for the cut points of the metadata trees: `random`, or 64 lowercase hex digits. The default is no salt.

To change the hash or the chunk profile later, copy the store with [`slicefs rehash`](#copy-a-store-slicefs-rehash).

The command prints one line on stdout. The first word is the result, and the settings of the store come after it:

```text
created  store  hash blake3-256  chunk-profile 4/8/32  boundary-salt none
exists   store  hash blake3-256  chunk-profile 4/8/32  boundary-salt none
```

| What is at `STORE` | What the command does | Exit code |
|---|---|---|
| No store: a new path or an empty directory | It makes the store and prints `created ...`. | 0 |
| A store with the same settings | It writes nothing. It prints `exists ...` on stdout, and `store exists, same settings: nothing was written` on stderr. | 0 |
| A store with different settings | It writes nothing. The error names each setting that is different. | 1 |
| A file, or a directory with other files | It writes nothing. The error is `<store> is not a store: ...`. | 1 |

You can run the same command again. A repeat does not change the store. If you do not give an option, the command uses its default. For example, `slicefs store create S` fails on a store with the hash `sha256`. With `--boundary-salt random`, a store that has a salt has the same setting.

If two `store create` commands run on one path at the same time, only one command makes the store. The other command reads the settings of that store. It prints `exists`, or it fails if its settings are different.

## Copy a directory tree into a store: `slicefs seed`

```text
slicefs seed [OPTIONS] <STORE> <SOURCE_DIR>
```

`seed` copies the files of `SOURCE_DIR` into a store. Make the store first with [`slicefs store create`](#make-a-store-slicefs-store-create). In a store that has no branch and no tag, `seed` makes the first commit on the branch of this host (`--branch` gives a different branch). If the command is successful, it prints nothing. If there is no store at `STORE`, `seed` also makes the store.

- If the store has data (a branch or a tag), `seed` makes a new root. This is a new tag with a snapshot object and no parent. `seed` makes no branch, and it does not change the other refs. It prints the ID of the tag. If the tag has a name, it prints the name after the ID.
- `--name NAME` sets the name of the tag. With `--name`, a seed into a new store also makes a tag, not a branch. Without `--name`, the name of the tag is the text of its ID. If a tag of the same tree has the name, the seed is successful: it prints the ID of that tag and writes a note to stderr. If a different ref has the name, the seed fails with exit code 1 and makes no tag.
- Without `--name`, a seed into a store with data makes no tag when a root of the store has the same tree. Such a root is a tag, or a branch whose last commit a seed made. Thus, when you do the same seed again, the seed makes no new root. A pin, a temporary branch, a deleted ref and a branch that a mount holds do not count. The seed is successful (exit code 0). It prints the ID of that root, and its name if it has one. It writes `note: the tag N exists with the same tree; nothing was made` on stderr (for a branch: `note: the branch N exists with the same tree; nothing was made`). If more than one root has the tree, the seed uses a tag before a branch. In each kind, it uses the oldest root. With `--tar-view`, the root must also have the same tar view. The seed reads and stores the files before it compares the tree. Thus a repeat takes the time of a seed, and a later collector run (`slicefs gc`) frees the stored data that no root holds.
- With `--name`, this rule does not apply. A seed of the same tree with a different name makes a new tag with that name. Thus one tree can have more than one name.
- `--dedup-from REF` gives a ref whose snapshot object `seed` reads. `seed` uses it to find objects that are in the store, and it does not store these objects again. To give more refs, use the option again, newest ref first. Each ref must have a snapshot object: a tag, or a branch whose last commit a seed made. If a ref has no snapshot object, the seed fails before it writes. This option finds objects of all sizes. If an object is not in the dedup map of small objects, `seed` finds it in the location table of a snapshot object.
- `--jobs N` sets the number of files that `seed` reads, cuts into chunks and stores at the same time. `N` is 1 or more. The default is the number of CPUs, but not more than 8. `N` does not change the result: for the same files, `seed` makes the same tree (the same root ID) at each value of `N`.
- `--tar-view` also stores the canonical tar of the seeded tree (a tar view) and links it from the commit. The view holds the tar headers and the IDs of the file chunks, so no file data is stored two times. `slicefs root tar` and `mount --tar` then give these bytes with no tar work (see [roots.md](roots.md#slicefs-root-tar-store-ref--o-file)). With `--name N`, if the tag `N` has the same tree but no view or another view, the seed fails: `the tag N exists with the same tree but has no tar view; use another name`.
- `--compression SPEC` sets the compression of the new data. The default is `zstd:3`, and `none` stores the data raw. See [Compression of new data](#compression-of-new-data---compression).
- `--hash NAME`, `--chunk-profile MIN/AVG/MAX` and `--boundary-salt random|HEX` have the same values as for `store create`. If `seed` makes the store, the store gets these settings. On a store that exists, a value that is different from the setting of the store is refused, and an option that you do not give keeps the setting of the store.

`seed` keeps these facts of the source files:

- It does not follow a symlink. It stores the symlink and its target.
- It stores a hard link as one file with more than one name.
- It keeps the mtime of each directory.
- It keeps a name that is not UTF-8 as its bytes. A mount reads such a name. A writable mount cannot make, rename or remove such a name (see [limits.md](limits.md#files-and-names)).
- It stores FIFOs and devices. It does not store a socket, and it writes `seed: skipped 1 socket` (or `seed: skipped N sockets`) on stderr.

With `--dedup-from`, `seed` writes the counts of the lookups on stderr: `dedup-from: N objects found in the base snapshots (R reads, U bases not read)`.

## Store a tar archive: `slicefs import`

```text
slicefs import [OPTIONS] <STORE> <INPUT>
```

`import` reads a tar archive (ustar, GNU or pax). It stores the tree of the archive as a new tag with a snapshot object and no parent, as a seed into a store with data does. `INPUT` is a file, or `-` for stdin: the command reads the archive in one pass. If the store is not there, `import` makes it with the default header (hash `blake3-256`, chunk profile 4/8/32 KiB). `import` has no `--hash` and no `--chunk-profile`. The command prints the ID of the tag, and the name if the tag has one.

- `--name NAME`, `--dedup-from REF`, `--compression SPEC` and the name rule are the same as for `seed`. Without `--name`, `import` always makes a new tag. The same-tree rule of `seed` does not apply to `import`.
- `--tar-view` also keeps the bytes of the archive as the tar view of the commit. `slicefs root tar` then writes the input bytes again, also the bytes after the end blocks. No file data is stored two times.
- A later member at the same path wins.
- An absolute path, a `..` part, or a hard link to a path that is not in the tree yet makes the import fail. Then the command exits with code 1, makes no tag, and prints `slicefs import error: import: the member at byte OFF (PATH): CAUSE`.
- The import refuses sparse members, members of a multi-volume archive, and archives that end before the two zero blocks.

The rules of the tar view are in [tar-view.md](../design/tar-view.md).

## Mount a store: `slicefs mount`

```text
slicefs mount [OPTIONS] --store <STORE> <MOUNTPOINT>
```

The mount writes the branch of this host, or the branch of `--branch`. If the branch has no commit, the mount makes the branch with an empty root directory. To mount another ref (a tag, a pin, or a commit), see [Mount a ref](roots.md#mount-a-ref).

The command stays in the foreground until the unmount. It does these steps:

1. It prints `Workers: <n> (default)` (or `(set)`) and an `Allocator:` line.
2. It makes the directory `MOUNTPOINT` if it is not there. A mount point that a mount uses now is refused: `mountpoint <path> is already in use: ...`.
3. It checks the store. A store with no header is refused: `store not found at <store>: it has no header (the tag sys/format); make one with: slicefs store create`.
4. It opens the branch and takes the writer lease of the branch (see [refs-overview.md](refs-overview.md#writer-leases)). If a crash left requests in the journal of the branch, the mount replays them and commits them.
5. It prints `SliceFS mounted at <mountpoint>`. On macOS, this line also gives the backend and the FUSE-T version.

A SIGTERM, a SIGINT (Ctrl+C) or a SIGHUP to the mount process unmounts the mount cleanly. A clean unmount makes a last commit and gives the lease back. Then the command prints `SliceFS unmounted.` and stops.

The most used options:

| Option | Default | What it does |
|---|---|---|
| `--commit-interval SECS` | `30` | Commit every SECS seconds when something changed. `0`: commit only at the unmount. |
| `--wal-strategy STRATEGY` | `per-op` | How the mount writes its request log. See [limits.md](limits.md#what-a-crash-can-lose). |
| `--compression SPEC` | `zstd:3` | Compression of new data: `none` (or `off`), `zstd`, `zstd:LEVEL` or `LEVEL`. `none` stores new data raw. See [Compression of new data](#compression-of-new-data---compression). |
| `--workers N` | Linux: half the CPUs, 1 to 8. macOS: 1. | Request worker threads. A value from 1 to 65536 is allowed. |
| `--dirty-budget SIZE`, `--dirty-limit SIZE`, `--meta-cache-size SIZE` | `64M`, `32M`, `64M` | Memory limits. See [limits.md](limits.md#memory-mount-options). |
| `--gc-interval SECS` | `0` (off) | Run the collector in a thread of a writable mount. See [roots.md](roots.md#space-and-cleanup). |
| `--allow-other` | off | Let other users use the mount. |
| `--root REF`, `--commit HASH --temp`, `--read-only` | - | Mount another ref. See [roots.md](roots.md#mount-a-ref). |
| `--root REF --tar` | off | Show the stored tar view of a tag or a pin as one read-only file. See [roots.md](roots.md#the-tar-view-as-a-file---tar). |
| `--force-takeover` | off | Take a branch at once from another writer. See [refs-overview.md](refs-overview.md#writer-leases). |
| `--backend fskit` | `fskit` | macOS only. FSKit is the only FUSE-T backend. `nfs` and `smb` are refused. |

These options are accepted and have no effect: `--cache-size` (a value other than 0 prints `--cache-size has no effect: the store keeps no object cache`) and `--force`. `--noatime` (do not update access times) is always on when you use the command line only. To set it off, use the key `mount.noatime = false` (see [config.md](config.md)).

The mount options can also come from a file or from variables. See [config.md](config.md).

### Compression of new data: `--compression`

`--compression SPEC` sets how SliceFS stores the new data of a mount, a seed, an import or a rehash copy.

- `none` or `off`: no compression. SliceFS stores each new object raw (as it is, with no compression). It also stores each page of a new snapshot object (the object that holds the metadata of a tag or a seed) raw. The mount prints `Compression of new data: none (stored raw).`
- `zstd`: zstd level 3.
- `zstd:LEVEL` or `LEVEL`: zstd at this level, 0 to 22. Level 0 is the default level of zstd (now 3). Level 0 is not "no compression".
- The default is `zstd:3`.

With zstd, SliceFS stores an object as a zstd frame (one block of zstd output) only when the frame is at least 1/16 smaller than the object. If not, SliceFS stores the object raw.

The setting applies only to new data. Data that is in the store keeps its form. Thus you can change the setting at each mount. One store can hold raw data and zstd data, and each reader reads the two forms. The store format does not change.

- If new data is equal to an object that is in the store, SliceFS does not store the data again. The object keeps its form.
- The collector (`slicefs gc` and `--gc-interval`) copies each object in its form.
- `slicefs rehash` reads each object and writes it again with its own `--compression` (default `zstd:3`). It does not keep the form of the object in `SRC`.
- These commands have no `--compression` and use `zstd:3`: the `root` commands (for example `root tag` and `root clone`), and a replay of a write log outside a mount (`root commit`).
- The store header is one object that `store create` (or the first `seed` or `import`) writes. SliceFS writes it with zstd level 1, before a command uses its `--compression`.
- Only the mount reads the key `mount.compression` and the variable `SLICEFS_MOUNT_COMPRESSION`. For `seed`, `import` and `rehash`, use the option.

## Unmount: `slicefs unmount`

```text
slicefs unmount [--store <STORE>] <MOUNTPOINT>
```

The command does these steps:

1. It tries a soft unmount: `fusermount3 -u`, then `fusermount -u`, then `umount`. If one works, it prints `Unmounted <mountpoint>`.
2. If no soft unmount works, it reads the mount table of the kernel. If the table does not have the mount point, the command stops with an error, and it stops no process. Else it prints `Soft unmount failed -- killing processes...`. It sends SIGTERM to each process that has a file open below the mount point (it finds them with `lsof +D`). On macOS, it also stops the FUSE-T server of this mount point (and of no other mount point).
3. Then it tries a force unmount: on macOS `diskutil unmount force`, then `umount -f`; on Linux `fusermount3 -uz`, `fusermount -uz`, then `umount -l`. If one works, it prints `Force-unmounted <mountpoint>`.
4. It waits until the mount process stops, at most 30 s. The mount process stops after its last commit and after it gives back the lease of its branch.

Step 2 stops the programs that use the mount. If possible, close them before you unmount.

With `--store`, the command waits until no mount of this machine uses the store. This is the reliable form. Without `--store`, it waits for the `slicefs mount` processes whose command line has the mount point. A mount point that you gave in another form at the mount (for example a relative path) is not found.

Errors:

- `Failed to unmount <mountpoint>. Try: sudo diskutil unmount force <mountpoint>` (macOS) or `Failed to unmount <mountpoint>. Try: sudo umount -l <mountpoint>` (Linux): no unmount step worked.
- `<mountpoint> is not mounted; no process was stopped.`: the soft unmount failed, and the mount table does not have the path. Step 2 and step 3 do not run.
- `<mountpoint> is unmounted, but <store> is still in use 30 s later: the SliceFS daemon has not exited. Wait for the daemon, or end it.`

## Look at a store: `slicefs stats`

```text
slicefs stats <STORE>
slicefs --json stats <STORE>
```

`stats` reads the last commit of the branch of this host (`--branch` names another). It works on a store that a mount uses. Then it prints `Note: store appears to be mounted; stats reflect the last commit of the branch only.` on stderr.

```text
SliceFS Store Statistics
========================
Logical bytes    : 390.63 KiB (400006 bytes)
Unique content   : 195.32 KiB (200006 bytes) (each distinct file content once)
CAS bytes        : 198.26 KiB (203016 bytes) (2 packs)
File dedup ratio : 2.00x (logical / unique content; whole-file duplicates)
Overall ratio    : 1.97x (logical / CAS bytes; block dedup and format cost included)
Content sharing  : 1 unique, 1 shared by 2, 0 shared by 3+
Mounted          : no
Store format     : 11
Chunk profile    : 4/8/32 KiB
Feature flags    : incompat refs (needs SliceFS v2.5; known here)
                   incompat engine (needs SliceFS v2.5; known here)
Access           : read-write
```

- `Logical bytes` and the ratios are for the files of that one branch. A branch that is not in the store gives `0 B`. `CAS bytes` (the bytes of the content-addressed store) is the size of all packs of the store.
- `Mounted` is `yes` when a mount of this machine uses the store, or when a writer (of any machine) has the lease of the branch.
- `Access` is `read-only` for a store that has a `ro_compat` feature flag that this release does not know (see [upgrade.md](upgrade.md#feature-flags)).

With `--json`, the command prints one object with the fields `logical_bytes`, `unique_content_bytes`, `physical_bytes`, `packs`, `file_dedup_ratio`, `overall_ratio`, `refcount_distribution`, `mounted`, `format`, `flags`, `chunk_profile` and `access`.

## Copy a store: `slicefs rehash`

```text
slicefs rehash [--to NAME] [--chunk-profile MIN/AVG/MAX] [--compression SPEC] [--dry-run] <SRC> [DST]
```

`rehash` writes a copy of the store `SRC` to the new store `DST`, with another hash, another chunk profile, or both. It copies each live object: the head of the branch and each ref. It does not change `SRC`.

- `--to` and `--chunk-profile` have the values of `SRC` as their default. At least one of them must be different, else the command is refused.
- `--compression SPEC` sets the compression of the objects of the copy. The default is `zstd:3`. The copy does not keep the form that an object has in `SRC`. See [Compression of new data](#compression-of-new-data---compression).
- `--dry-run` reads and checks `SRC`, and tells what a real run copies. It writes nothing, and `DST` is not necessary.
- Until the copy is complete, no command opens `DST`. If the copy stops, run the same command again to complete it.
- No mount may write `SRC` during the copy.

The last lines of a run look like this:

```text
Rehash to sha256, chunk profile 4/8/32 KiB: 2 roots (3 refs), copied into st3.
Read: 14 values, 200466 bytes; each object read was verified.
Written: 14 values; objects put: 33 (202136 bytes before compression).
The source store was not changed.
store disk usage: source 203556 bytes (3 packs), copy 203623 bytes (3 packs)
```

## Free space and check a store

- `slicefs gc <STORE>` deletes the refs whose end time is over and frees the packs that no ref and no lease uses. See [Space and cleanup](roots.md#space-and-cleanup).
- `slicefs scrub <STORE>` reads each stored object and lists the files that a bad object damages. See [scrub.md](scrub.md).

## S3 stores

A store can be in an S3 bucket: give `s3://BUCKET/PREFIX` (or `s3://BUCKET`) in place of the store directory. An S3 store keeps the same objects and refs as a directory store.

- The S3 code is in the cargo feature `s3`. The release binaries have it. A build without it refuses an S3 store: `s3:// stores need the s3 feature: build slicefs with --features s3`.
- An S3 store needs `--local-dir DIR`, else the command stops: `an s3:// store needs --local-dir DIR: the write log and the temporary files of this machine are kept there`. The journals, the temporary files and the `ctl/` folder of a mount go into a folder of that store in `DIR`.
- The login is the standard login of AWS: the variables `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, a profile, and so on. SliceFS never takes a key as an option.
- The S3 server must support conditional writes (the headers `If-None-Match` and `If-Match`).

The global options for S3 (each also has a configuration key, see [config.md](config.md)):

| Option | What it does |
|---|---|
| `--s3-endpoint URL` | The URL of an S3 server that is not Amazon. The URL must have no user name and no password. |
| `--s3-region REGION` | The region of the bucket. Default: `AWS_REGION`, or the profile. |
| `--s3-path-style` | Put the bucket into the path of the URL. Most S3 servers that are not Amazon need this. |
| `--s3-allow-http` | Allow plain HTTP to a host that is not this machine. Then other parties on the network can read and change the data. Use it only with a test server. |
| `--s3-ca-file FILE` | A file with more certificates to trust. |

Plain HTTP to this machine is allowed without `--s3-allow-http`.

Example:

```text
slicefs --s3-endpoint http://127.0.0.1:7070 --s3-path-style --local-dir /var/lib/slicefs \
  mount --store s3://my-bucket/store1 /mnt/data
```

## Exit status

| Code | What it means |
|---|---|
| 0 | The command worked. |
| 1 | The command was refused or failed. The message on stderr says why. With `--json`, the message is one JSON object `{"error": "..."}`. |
| 2 | The command line is wrong (an unknown option, no value for a necessary argument, or a bad value). `slicefs scrub` also exits with 2 when it cannot run (see [scrub.md](scrub.md#exit-status)). |
