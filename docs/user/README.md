# SliceFS user guide

This page lists the pages of the user guide. It also tells you how to make a store, mount it, unmount it, and look at it. Run `slicefs --help` and `slicefs <command> --help` for the full list of options.

## The pages

| Page | What it tells you |
|---|---|
| [Install SliceFS](install.md) | Install SliceFS with Homebrew, a `.deb` or `.rpm` package, the Docker image or an archive, and verify the release files. |
| [Quick start](quick-start.md) | Make a store, mount it, copy files into it, see the dedup ratio, and unmount it. A check in CI (continuous integration) runs each command again and compares the output. |
| This page | Make a store (`store create`), copy a directory tree into it (`seed`), store a tar archive (`import`), `mount`, `unmount`, `stats`, `rehash`, and S3 stores. |
| [SliceFS commands](commands.md) | The help text of each command and each option. The text is the same as the output of `slicefs <command> --help`. |
| [Branches, tags and pins](roots.md) | The `slicefs root` and `slicefs pin` commands, `slicefs root tar`, a mount of a ref, `slicefs gc` and the expiry of refs. |
| [Refs, leases, holds and journals](refs-overview.md) | How writer leases, reader holds and local journals keep data safe. |
| [Check a store with scrub](scrub.md) | `slicefs scrub` and what to do after it finds damage. |
| [Configuration](config.md) | The configuration file, the `SLICEFS_*` variables and which value wins. |
| [The machine id](machine-id.md) | When a mount needs a machine id, and how to set one. |
| [Status, crash guarantees and limits](limits.md) | What SliceFS promises, the limits, the platforms and the known issues. |
| [Upgrade a store](upgrade.md) | The store format that this release reads, and what to do with an older store. |
| [Troubleshooting](troubleshooting.md) | The messages for a mount that does not start, a busy unmount, FUSE-T problems and a refused store format. For each message: what it means and what to do. |
| [Report a bug](reporting-bugs.md) | How to run `slicefs report`, how to keep the messages of a mount, and what not to paste into an issue. |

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
- `--chunk-profile MIN/AVG/MAX` sets the FastCDC chunk sizes (the sizes of the content-defined chunks) in KiB. Each value is a power of two, with `MIN < AVG < MAX`, and `MAX` is at most 16384 (16 MiB). The default is `4/8/32`. Each chunk of 1 MiB (1024 KiB) or more goes into its own object. A profile with a MIN of 1024 or more gives one object for each chunk. Such a store has about one object for each such chunk. Thus it has many more objects than a store with the default profile for the same data.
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
slicefs seed [OPTIONS] --name <NAME> <STORE> <SOURCE_DIR>
```

`seed` copies the files of `SOURCE_DIR` into a store as the tag `NAME`. The store must be there before the seed: make it with [`slicefs store create`](#make-a-store-slicefs-store-create). `store create` sets the store settings. `seed` has no store settings: the options `--hash`, `--chunk-profile` and `--boundary-salt` are options of `store create` only.

```sh
slicefs store create ./store
slicefs seed ./store ./src --name src-1
```

The seed makes the tag `src-1`, with a snapshot object and no parent. It prints the ID and the name of the tag on stdout (`ID NAME`). It does not change the other refs. A mount of a tag is read-only. To write to the tree in a mount, make a branch from the tag, and then mount the branch:

```sh
slicefs root clone ./store src-1 --name main
slicefs mount --store ./store --root main ./mnt
```

`seed` makes only a tag, and never a branch. To make a branch explicitly, use `slicefs root create`, `slicefs root clone` (branch by default) or `slicefs root keep` on a temporary branch. A writable mount can also create the absent host branch. `root clone --kind tag` makes a tag. The global option `--branch` has no effect on `seed`. See [roots.md](roots.md).

### Run the same seed again

`--name NAME` is necessary. A command line with no `--name` is a usage error, with exit code 2. You can run the same seed again. The result depends on the tag `NAME` and on the tree of `SOURCE_DIR`:

| Case | stdout | stderr | Exit code | What the seed writes |
|---|---|---|---|---|
| There is no tag `NAME` | `ID NAME` of the new tag | nothing, or `note: the tree is the same as tag OTHER` | 0 | a new tag `NAME` |
| The tag `NAME` has the same tree | `ID NAME` of that tag | `note: tag NAME exists with the same tree; nothing was made` | 0 | nothing |
| The tag `NAME` has another tree | nothing | `slicefs seed error: tag NAME is taken by another tree` | 1 | nothing |
| The tag `NAME` is deleted while the seed runs | nothing | `slicefs seed error: the tag NAME was deleted while this command ran; nothing was made` | 1 | nothing |
| There is no store at `STORE` | nothing | `slicefs seed error: no store at STORE; run slicefs store create STORE` | 1 | nothing: no directory and no header |

- The note `note: the tree is the same as tag OTHER` names one tag: the oldest tag of the same tree. Only tags count. The seed stores the data of the new tag again, unless `--dedup-from` gives a ref that has the data.
- A repeat reads all files of `SOURCE_DIR` again and computes the tree, because it must know the tree. It writes nothing into the store: it opens no writer and takes no lease. With `--dedup-from`, a repeat writes no `dedup-from:` line.
- While a repeat runs, it keeps the metadata nodes of the tree in a new folder in the temporary folder of the system. Each run makes its own folder. Only the user who runs the command can read that folder (mode 0700). The repeat removes the folder at the end, also after an error. If you kill a repeat (for example with `kill -9`), the folder stays.
- A deleted name stays taken until a collector run frees it. While the name is taken, the seed fails with exit code 1: `slicefs seed error: the name NAME is taken: a ref has this name, or it was deleted and the collector has not freed the name yet`.
- If the tag `NAME` is damaged, the seed fails with exit code 1 and writes nothing. The error names the tag, for example `slicefs seed error: the tag NAME: its note does not read: CAUSE`.
- A path that holds other files is not a store. The seed fails with the text of `store create`: `<store> is not a store: ...`.

### Options of seed

- `--name NAME` sets the name of the tag. It is necessary.
- `--dedup-from REF` gives a ref whose snapshot object `seed` reads. `seed` uses it to find objects that are in the store, and it does not store these objects again. To give more refs, use the option again, newest ref first. Each ref must have a snapshot object: a tag, or a branch whose last commit a seed made. If a ref has no snapshot object, the seed fails before it writes. This option finds objects of all sizes. If an object is not in the dedup map of small objects, `seed` finds it in the location table of a snapshot object.
- `--jobs N` sets the number of files that `seed` reads, cuts into chunks and stores at the same time. `N` is 1 or more. The default is the number of CPUs, but not more than 8. `N` does not change the result: for the same files, `seed` makes the same tree (the same root ID) at each value of `N`.
- `--tar-view` also stores the canonical tar of the seeded tree (a tar view) and links it from the commit. The view holds the tar headers and the IDs of the file chunks, so no file data is stored two times. `slicefs root tar` and `mount --tar` then give these bytes with no tar work (see [roots.md](roots.md#slicefs-root-tar-store-ref--o-file)). If the tag `NAME` has the same tree but no view, the seed fails: `the tag NAME exists with the same tree but has no tar view; use another name`. For a seed, a tag `NAME` of the same tree with a view counts as the same, and the seed writes nothing. The repeat does not make the view again, so it does not compare the views.

`seed` keeps these facts of the source files:

- It does not follow a symlink. It stores the symlink and its target.
- It stores a hard link as one file with more than one name.
- It keeps the mtime of each directory.
- It keeps a name that is not UTF-8 as its bytes. A mount reads such a name. A writable mount cannot make, rename or remove such a name (see [limits.md](limits.md#files-and-names)).
- It stores FIFOs and devices. It does not store a socket, and it writes `seed: skipped 1 socket` (or `seed: skipped N sockets`) on stderr.

With `--dedup-from`, `seed` writes the counts of the lookups on stderr: `dedup-from: N objects found in the base snapshots (R reads, U bases not read)`.

## Store a tar archive: `slicefs import`

```text
slicefs import [OPTIONS] --name <NAME> <STORE> <INPUT>
```

`import` reads a tar archive (ustar, GNU or pax). It stores the tree of the archive as the tag `NAME`, with a snapshot object and no parent. `INPUT` is a file, or `-` for stdin: the command reads the archive in one pass. The store must be there before the import: make it with `slicefs store create`. The command prints the ID and the name of the tag (`ID NAME`).

- `--name NAME` is necessary. The rules of a repeat are the same as for `seed` (see [Run the same seed again](#run-the-same-seed-again)). The texts have `import` in place of `seed`, for example `slicefs import error: tag NAME is taken by another tree` and `slicefs import error: no store at STORE; run slicefs store create STORE`. A repeat from stdin reads the input one time.
- `--dedup-from REF` is the same as for `seed`.
- `--tar-view` also keeps the bytes of the archive as the tar view of the commit. `slicefs root tar` then writes the input bytes again, also the bytes after the end blocks. No file data is stored two times. In a repeat with `--tar-view`, the import also compares the view roots. A tag `NAME` of the same tree with no view is refused: `the tag NAME exists with the same tree but has no tar view; use another name`. A tag `NAME` of the same tree with another view is refused: `the tag NAME exists with the same tree but has another tar view; use another name`.
- A later member at the same path wins.
- An absolute path, a `..` part, or a hard link to a path that is not in the tree yet makes the import fail. Then the command exits with code 1, makes no tag, and prints `slicefs import error: import: the member at byte OFF (PATH): CAUSE`.
- The import refuses sparse members, members of a multi-volume archive, and archives that end before the two zero blocks.

The rules of the tar view are in [tar-view.md](../design/tar-view.md).

## Mount a store: `slicefs mount`

```text
slicefs mount [OPTIONS] --store <STORE> <MOUNTPOINT>
```

The mount writes the branch of this host, or the branch of `--branch`. If the branch has no commit, the mount makes the branch with an empty root directory. Then it commits the branch immediately. Thus `root list` and `root commit` see the branch from the start of the mount. To mount a different ref (a tag, a pin, or a commit), see [Mount a ref](roots.md#mount-a-ref).

The command stays in the foreground until the unmount. It does these steps:

1. It prints `Workers: <n> (default)` (or `(set)`) and an `Allocator:` line.
2. It makes the directory `MOUNTPOINT` if it is not there. A mount point that a mount uses now is refused: `mountpoint <path> is already in use: ...`.
3. It checks the store. A store with no header is refused: `store not found at <store>: it has no header (the tag sys/format); make one with: slicefs store create`.
4. It opens the branch and takes the writer lease of the branch (see [refs-overview.md](refs-overview.md#writer-leases)). If a crash left requests in the journal of the branch, the mount replays them and commits them.
5. It prints `SliceFS mounted at <mountpoint>`. On macOS, this line also gives the backend and the FUSE-T version.

A SIGTERM, a SIGINT (Ctrl+C) or a SIGHUP to the mount process requests a clean unmount. A clean unmount makes a last commit and gives the lease back. Then the command prints `SliceFS unmounted.` and stops. If the unmount cannot store a file that is still open, the command exits with code 75 when the store was busy and the write log stays. It exits with code 1 for another error, or when the mount uses `no-wal`. The error tells what stays (see [config.md](config.md)). A signal to the store process (the first mount of the store) unmounts every mount of the store on this machine in the same way. Each mount has 5 s to unmount (the key `mount.unmount_limit`). After that wait SliceFS attempts forced teardown and the final commit. After a stop, the final commit gives up when no pack upload ends for that time, if that time is shorter than `mount.stall_limit`. Thus the whole stop can take more time than the limit. A busy macOS FSKit mount can remain mounted after the processes exit ([#786](https://github.com/o2alexanderfedin/slicefs/issues/786)); see [config.md](config.md). Programs using a stopped mount get I/O errors. A signal to a later `slicefs mount` ends only the mount of that command.

The most used options:

| Option | Default | What it does |
|---|---|---|
| `--commit-interval SECS` | `30` | Commit every SECS seconds when something changed. `0`: commit only at the unmount. |
| `--wal-strategy STRATEGY` | `per-op` | How the mount writes its request log. See [limits.md](limits.md#what-a-crash-can-lose). |
| `--compression SPEC` | `zstd:3` | Compression of new data: `zstd`, `zstd:LEVEL` (1-22) or `none`. `none` gives the default zstd level. |
| `--workers N` | Half the CPUs: 1 to 8 on Linux, 1 to 4 on macOS. | Request worker threads. A value from 1 to 65536 is allowed. |
| `--dirty-budget SIZE`, `--dirty-limit SIZE`, `--meta-cache-size SIZE` | `64M`, `32M`, `64M` | Memory limits. See [limits.md](limits.md#memory-mount-options). |
| `--gc-interval SECS` | `0` (off) | Run the collector in a thread of a writable mount. See [roots.md](roots.md#space-and-cleanup). |
| `--allow-other` | off | Let other users use the mount. |
| `--root REF`, `--commit HASH --temp`, `--read-only` | - | Mount another ref. See [roots.md](roots.md#mount-a-ref). |
| `--root REF --tar` | off | Show the stored tar view of a tag or a pin as one read-only file. See [roots.md](roots.md#the-tar-view-as-a-file---tar). |
| `--force-takeover` | off | Take a branch at once from another writer. See [refs-overview.md](refs-overview.md#writer-leases). |
| `--backend fskit` | `fskit` | macOS only. FSKit is the only FUSE-T backend. `nfs` and `smb` are refused. |

These options are accepted and have no effect: `--cache-size` (a value other than 0 prints `--cache-size has no effect: the store keeps no object cache`) and `--force`. `--noatime` (do not update access times) is always on when you use the command line only. To set it off, use the key `mount.noatime = false` (see [config.md](config.md)).

The mount options can also come from a file or from variables. See [config.md](config.md).

## Unmount: `slicefs unmount`

```text
slicefs unmount [--store <STORE>] <MOUNTPOINT>
```

The command does these steps:

1. It tries a soft unmount: `fusermount3 -u`, then `fusermount -u`, then `umount`. If one works, it prints `Unmounted <mountpoint>`.
2. If no soft unmount works, it reads the mount table of the kernel. If the table does not have the mount point, the command stops with an error, and it stops no process. Else it prints `Soft unmount failed -- killing processes...`. It sends SIGTERM to each process that has a file open below the mount point (it finds them with `lsof +D`). If `lsof` gives no answer in 5 s, the command prints a note and continues. On macOS, it also stops the FUSE-T server of this mount point (and of no other mount point).
3. Then it tries a force unmount: on macOS `diskutil unmount force`, then `umount -f`; on Linux `fusermount3 -uz`, `fusermount -uz`, then `umount -l`. If one works, it prints `Force-unmounted <mountpoint>`.
4. It waits until the mount at the mount point ends, at most 30 s. A mount ends after its last commit and after it gives back the lease of its branch. If the mount process serves no other mount, the command also waits until that process stops.

Step 2 stops the programs that use the mount. If possible, close them before you unmount.

Without `--store`, the command finds the `slicefs mount` processes whose command line has the mount point. Then it looks in the open files of these processes to find the mount of the mount point. It waits only for that mount. If you gave the mount point in a different form at the mount (for example, a relative path), the command does not find it. With `--store`, the command also uses the pid in the lock of the store. This form is more reliable.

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
- `Live mount counters` show how often each wait or limit of a mount gave an EIO or a busy error. A mount keeps these counters in memory only. They start at zero when the mount starts. When a mount of the store runs, `stats` asks it for the counters and shows them in the section `Live mount counters`. In JSON, they are in the object `live.busy_sources`. Its keys are `slot_wait`, `step_wait`, `step_tries`, `request_deadline`, `gate_deadline`, `parked_queue_space` and `busy_limit`.

  Two more counters are not busy sources. They are flat keys of `live`, next to `busy_sources`: `live.steps_dropped` and `live.step_fallbacks`. The text rows are `Steps dropped` and `Step fallbacks`. They count steps, not errors.

  A write runs in steps. A step is dropped when another request of the same file changes the file while the step runs. SliceFS then tries the step again. `Steps dropped` is the number of dropped steps. After `write.step_fallback` dropped steps in a row, the next step runs with the file locked. This is a fallback step. `Step fallbacks` is the number of these steps (see [config.md](config.md) for the key).

  A value above 0 in `Steps dropped` means that requests of one file met each other. This is not a fault. A `live` object of an older mount does not have these keys. Read a missing key as 0.

  When no mount runs, there is no section and no key `live`. When the mount is an older release, or it does not answer in 10 s, `stats` prints a note on stderr and no live section. The exit code stays 0.

With `--json`, the command prints one object with the fields `logical_bytes`, `unique_content_bytes`, `physical_bytes`, `packs`, `file_dedup_ratio`, `overall_ratio`, `refcount_distribution`, `mounted`, `format`, `flags`, `chunk_profile`, `access` and `live`. The field `live` is there only when a mount of the store runs.

## Copy a store: `slicefs rehash`

```text
slicefs rehash [--to NAME] [--chunk-profile MIN/AVG/MAX] [--dry-run] <SRC> [DST]
```

`rehash` writes a copy of the store `SRC` to the new store `DST`, with another hash, another chunk profile, or both. It copies each live object of each ref of `SRC` (each branch, tag, pin and temporary branch). An expired temporary branch is also copied, so the copy loses no data. The expiry pass of the copy removes it, as in `SRC`. `SRC` does not need a branch. A store that has only tags is also copied (for example, a store after `store create` and `seed --name`). If `SRC` has no ref (for example, a new store after `store create`), the copy is an empty store with the new settings. Before the copy, `rehash` completes the recovery of `SRC` that is not done yet. If the write log of a branch of `SRC` on this machine has writes that no commit has, `rehash` replays these writes and commits them. For example, a mount or a temporary mount that did not end cleanly leaves such writes. This commit is the same commit that a mount makes when it starts. Then `rehash` copies the store. It makes no other change to `SRC`.

- `--to` and `--chunk-profile` have the values of `SRC` as their default. At least one of them must be different, else the command is refused.
- `--dry-run` reads and checks `SRC`, and tells what a real run copies. It also tells which branches a real run replays first, and which branches have a lease (the right of one writer to write a branch). It writes nothing, and `DST` is not necessary.
- Until the copy is complete, no command opens `DST`. If the copy stops, run the same command again to complete it.
- If a live mount (on this machine or on another machine) holds a branch of `SRC`, the branch is in use, and the command is refused. Stop the mount, then run the command again. If a mount stopped and did not end cleanly, its lease is ended and its write log is replayed.

The last lines of a run look like this:

```text
Rehash to sha256, chunk profile 4/8/32 KiB: 2 roots (3 refs), copied into st3.
Read: 14 values, 200466 bytes; each object read was verified.
Written: 14 values; objects put: 33 (202136 bytes before compression).
The source store was not changed.
store disk usage: source 203556 bytes (3 packs), copy 203623 bytes (3 packs)
```

If the run replayed a write log, the line `The source store was not changed.` is replaced by this line: `The source store got the recovery commit of N branch(es) first, as a mount start makes it; the copy has those writes.`

## Free space and check a store

- `slicefs gc <STORE>` deletes the refs whose end time is over and frees the packs that no ref and no lease uses. See [Space and cleanup](roots.md#space-and-cleanup).
- `slicefs scrub <STORE>` checks objects reachable from the live root and current refs and lists affected files. It is not a scan of every stored copy. See [scrub.md](scrub.md).

## S3 stores

A store can be in an S3 bucket: give `s3://BUCKET/PREFIX` (or `s3://BUCKET`) in place of the store directory. An S3 store keeps the same objects and refs as a directory store.

- The S3 code is in the cargo feature `s3`. The release binaries have it. A build without it refuses an S3 store: `s3:// stores need the s3 feature: build slicefs with --features s3`.
- An S3 store needs `--local-dir DIR`, else the command stops: `an s3:// store needs --local-dir DIR: the write log and the temporary files of this machine are kept there`. The journals and the temporary files go into a folder of that store in `DIR`. The `ctl/` folder of a mount goes into the run folder of the user (the key `run_dir`, see [config.md](config.md)).
- The login is the standard login of AWS: the variables `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY`, a profile, and so on. SliceFS never takes a key as an option.
- The S3 server must support conditional writes (the headers `If-None-Match` and `If-Match`). Freeing deleted ref names also requires safe version-conditional deletion (`DeleteObject` with `If-Match`); if the backend reports that this is unsupported, GC leaves the tombstones in place.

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
| 2 | The command line is wrong (an unknown option, no value for a necessary argument, a necessary option that is not there, such as `--name` of `seed` and `import`, or a bad value). `slicefs scrub` also exits with 2 when it cannot run (see [scrub.md](scrub.md#exit-status)). |
| 3 | Only `slicefs gc` uses this code. The store-index step failed, and the next gc tries the index step again. See [roots.md](roots.md#exit-status-of-slicefs-gc). |
| 75 | The store is busy: no pack upload of the store ended for the stall limit (`mount.stall_limit`). For the final commit of a mount after a stop, the time is `mount.unmount_limit` when that is less. Nothing is lost. Run the same command again later. A mount that exits with 75 leaves a write log, and the next mount replays it. |
