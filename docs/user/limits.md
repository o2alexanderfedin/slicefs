# Status, crash guarantees and limits

This page tells you what SliceFS promises today, what it does not promise,
and the limits of a store. The design source of the limits is
[docs/design/limits.md](../design/limits.md).

## Status

- Store format 11 is frozen. Each later release reads a store
  of format 11 that `v2.6.0` made, or converts it with a documented command
  ([#156](https://github.com/o2alexanderfedin/slicefs/issues/156)). See
  [Stability](../design/store-format.md#stability).
- This release reads and writes store format 11 only. It refuses a store of
  a format before 11 and changes nothing in it. See
  [Upgrade a store](upgrade.md).
- There is no migration tool. The issue for a tool
  ([#155](https://github.com/o2alexanderfedin/slicefs/issues/155)) is
  closed with no tool. Keep a copy of your files outside the store.

## Crash guarantees

### What fsync promises

- With a WAL strategy that records requests, a successful `fsync` syncs
  the branch's write log through the call. This covers recorded changes
  to all files and metadata in that branch, not other branches. A successful
  `fsyncdir` or commit also syncs that branch's log. `fsync` may flush
  dirty content and manifests into the store, but does not publish a new
  branch head. With the `no-wal` strategy, fsync does not make uncommitted
  requests recoverable after a crash.
- On macOS, a sync uses `F_FULLFSYNC`. A plain `fsync` on macOS does
  not flush the drive cache.

### What a crash can lose

The default log mode is `per-op` (`slicefs mount --wal-strategy`). The following table applies to modes that record requests, not `no-wal`.

| Event | Changes before the last sync | Changes after the last sync |
|---|---|---|
| The daemon stops (`kill -9`, a panic, an OOM kill) | Kept | `per-op`: each completed request is kept. `flush-on-fsync` and `periodic`: the last 4 MiB of log records, at most, can be lost. |
| Power loss or a crash of the operating system | Kept | Lost. A commit syncs the log every 30 s (`--commit-interval`) when something changed. Thus you lose about that much, or less. |

- A request that runs at the time of the crash can be applied in part. For
  example, a large write can come back with only its first part.
- With `flush-on-fsync` or `periodic`, a file can come back shorter than
  it was written. It then holds a correct first part of the data.
- `--wal-strategy no-wal` has no request log. Commits and ref changes are
  still written and synced. But on a crash, the requests since the last
  commit are lost. Use it only for tests.

### What replay does at mount

Each branch has its own write log (the journal of the branch) on this
machine.

1. The mount opens the branch and its write log. If another machine had the
   branch after the last write to this log, the log is set aside and not
   replayed. The mount prints where the log is.
2. It runs again, in order, each log record that no commit covers.
3. It stops at the first record with a bad CRC, a short read or a gap in
   the record numbers (a cut last record). The records before it are kept.
4. If a record does not apply, the mount stops with an error that names
   the record. Nothing is lost with no message.
5. It commits the replayed state to the branch. The write log is then empty.
   It prints `Replayed <n> request(s) from the write log of the branch <name>
   (<m> skipped).`

A mount can be killed with `kill -9`. The next mount of the same branch on the same machine then takes the branch at once. It does not wait. A machine can restart. If the machine has an id, the next mount takes the branch after one renew time (about 32 s). See [The machine id](machine-id.md).

### What the crash tests check

The crash tests run a live mount on Linux in Docker, with the default
settings. Four processes change the files at the same
time. They use create, write in place, append, truncate, rename, unlink, mkdir,
rmdir and fsync. At the same time, a ref actor (a test process) runs ref and pin
commands beside the mount: `root create`, `root clone` (a branch or a tag),
`root delete`, `root commit` (half of them with `--snapshot --name`),
`pin add --ref <branch>`, `pin add <hash>` and `pin rm`. Only `root commit`
goes through the mount. Then the test stops the daemon at a random time. In
half of the rounds of the `kill` mode, the test first waits (at most 20 s)
until the mount runs a `root commit` or a `root commit --snapshot` (one kind
per round). It then stops the daemon while the mount runs that command.
After the remount, it checks:

- Each change before the last `fsync` reply is there.
- There is no file, size or byte that a process did not make.
- Each ref that a command made and acknowledged is there, with its name,
  kind and commit. Each acknowledged `root commit` is the commit of the
  mounted branch at the crash, or an ancestor of it. The test follows the
  history of that branch in the store. After a commit that a GC freed, the test follows the
  parent links that the mount writes to its log for each commit.
- No ref that a command removed and acknowledged comes back.
- `slicefs root log` reads every ref.
- One tag or pin of the ref actor mounts read-only, and its root lists.
- `slicefs scrub` exits 0 and reports `clean`.

Two modes:

- `kill`: `kill -9` of the daemon.
- `stop`: `docker kill` of the whole container.

CI runs 50 rounds of the `kill` mode and 50 rounds of the `stop` mode
(`.github/workflows/crash.yml`):

- on each push to the `main` branch and to a branch whose name starts with
  `ci/`;
- each night, on the `develop` branch;
- by hand, with 1 to 50 rounds.

The soak test runs the same load for a long time (2 hours by default), with a
clean unmount and a check every 600 s. It also reads the peak memory of the
daemon (VmHWM). It runs only by hand or from a branch whose name starts with
`ci/soak/`. The soak has no ref actor.

What the tests do not check:

- **Power loss.** Docker shares the kernel of the host. Thus the page cache
  of the disk survives both modes. A container stop is not a power-loss
  test.
- macOS.
- The log modes other than `per-op`.

For the details, see "Crash tests" in
[docs/design/write-log.md](../design/write-log.md#crash-tests).

## Limits

### Files and names

| Item | Limit |
|---|---|
| Size of one file | 1 TiB for a write or a truncate in a mount: past it, the request fails with `EFBIG`. `slicefs seed` copies a larger file without this check. In a mount, a write or a truncate past 1 TiB of such a file also fails. |
| Chunk sizes (FastCDC) | 4/8/32 KiB (minimum, average, maximum) by default. `slicefs store create --chunk-profile` sets other sizes for a new store. A store keeps its sizes for its life. Each chunk of 1 MiB (1024 KiB) or more goes into its own object. A profile with a MIN of 1024 or more gives one object for each chunk. |
| Inode IDs | 64-bit, allocated per tree lineage, with no reuse by that allocator. The arithmetic boundary is not a measured capacity. |
| Immediate subdirectories | 2^32−3 while the 32-bit directory link count is exact; the current code does not guarantee clean overflow handling ([#670](https://github.com/o2alexanderfedin/slicefs/issues/670)). Ordinary files do not increase this count. |
| Length of one name | 1 to 255 bytes. A name is bytes: it can be UTF-8 or not. It has no 0 byte and no `/`. |
| New names on a writable mount | UTF-8 only. A name that is not UTF-8 gives `EINVAL` in create, mkdir, mknod, symlink (name and target), link, rename (both names), unlink and rmdir ([#555](https://github.com/o2alexanderfedin/slicefs/issues/555)). Thus a writable mount cannot remove or rename such a name from a seed. A read of such a name works. |
| Metadata of one member of a tar archive (`slicefs import`) | 1 MiB (pax records, GNU long names) |
| Length of one xattr name | 1 to 255 bytes |

### Memory (mount options)

| Option | Default | What it limits |
|---|---|---|
| `--dirty-budget` | `64M` | Data written but not stored yet, of all open files together. At least `4M`. |
| `--dirty-limit` | `32M`, or `--dirty-budget` if that is less | The same, for one file that is changed in place. Not above `--dirty-budget`. |
| `--meta-cache-size` | `64M` | The node cache of the metadata trees. A small cache makes the reads of metadata slower. It does not change a result. |
| `--workers` | Half the CPUs, at least 1. At most 8 on Linux, at most 4 on macOS. | Request worker threads. Each worker adds some memory. A value that you give can be from 1 to 65536. |

- A file that is written from start to end (a stream) can also hold
  writes that come out of order. The limit is a fixed window of 64 MiB. The
  `--dirty-limit` value does not change this window.
- `--cache-size` is accepted and has no effect.
- The default limits do not change with the memory limit of a container
  ([#166](https://github.com/o2alexanderfedin/slicefs/issues/166)).

More about these options: the mount options in [README.md](README.md#mount-a-store-slicefs-mount)
and `slicefs mount --help`.

### Mounts and refs

- One store process per store on one machine
  ([#92](https://github.com/o2alexanderfedin/slicefs/issues/92)). The first
  mount of a store becomes the store process. It holds the `flock` on the
  file `ctl/mounted.lock`. A later mount of the same store joins it. The
  store process serves at most 64 mounts. Each mount has its own root, and a
  branch has one writable mount. On all machines, the lease of the branch is
  the only fence of a writer. A second writer of the same branch is refused
  with the busy text of the lease.
- The first mount sets the options of the whole store: the options that set
  how the store process runs (for example `--local-dir`, `--workers`,
  `--commit-interval` and `--gc-interval`). A later mount with another value
  for one of these options is refused. Each mount has its own root, its own
  mount point, and its own values of `--read-only`, `--follow-interval`,
  `--tar`, `--force-takeover`, `--hash` and `--chunk-profile`.
- For a store at a URL (`s3://`), `--local-dir` is also an option of the
  whole store. The `ctl/` folder of such a store is in the run folder of the
  user (the key `run_dir`). This folder is the same for each `--local-dir`.
  Thus there is one store process for each store and user on one machine.
  While the store process runs, SliceFS refuses a mount of the store with a
  different `--local-dir`. The mounts of a different user are in their own
  store process. If there is no run folder (no key `run_dir`, no
  `XDG_STATE_HOME` and no `HOME`), the old rule applies: one store process
  for each `--local-dir`, and the mount prints a note. After an update from
  v2.7.0, a mount of the older release must end before a new mount of the
  same store starts. If it does not end, SliceFS refuses the new mount, and
  the message tells you why.
- GC runs beside all mounts of a store: the timer runs it, and `slicefs gc`
  runs it. The collector round of the store engine is the cut (one
  consistent view) of all writers of the store, on this machine and on other
  machines. The cut includes the leases of the writers, the holds of tag and
  pin mounts, and the branch heads. Thus a round frees nothing that a mounted
  root uses. No root stops during a round.
- Writers in the same process can find one another's stored packs through
  sibling lookup; packs still buffered by a writer give no hit. An `fsync`
  may flush dirty content and manifests before syncing the branch log, but
  does not publish the branch head. Two roots can therefore store duplicate
  content before the other's pack is discoverable. A later GC can remove
  the extra copy.
- The memory of the store process increases with the number of roots. Each
  root has its own dirty budget, metadata cache and index of places. The
  memory for one file stays bounded.
- A panic in one root stops the store process, and thus every root of the
  store. At the next mount, each root replays its own write log.
- A crash of the store process (for example `kill -9`) ends all its mounts.
  At the next mount, each root replays its own write log. A root does not
  replay the write log of a different root. A GC between the crash and the
  next mount of a root does not cause a loss of data from the write log of
  that root. The replay needs only the head of the branch and the write log.
  A later `slicefs mount` that joined the store process ends with an error
  when the store process ends. On Linux, run `umount -l` on its mount point
  before the next mount at that mount point.
- A `--read-only` mount with no store process runs alone in its own process.
  It holds its own lock file in `ctl/`. `slicefs root list` and
  `slicefs report` of this machine use that file. If the mount cannot make
  that file, it prints a note. The note says that these two commands do not
  show the mount. A program that embeds SliceFS can start a read-only mount
  through `start()`. Such a mount has no lock file in `ctl/`.
- There is one exception to the store process.
  A store that this release can only read (it has a `ro_compat` flag that this
  release does not know) mounts read-only with a shared `flock` on the store
  folder. Thus two such mounts can run at the same time. Such a mount writes
  one hold lease record for its commit, and no other data. A collector on
  another machine does not delete what the mount reads, because of this
  record. The mount renews the record and removes it at the unmount. A file
  system with no `flock` gives no lock.
  On such a file system, a mount takes no `mounted.lock` and no server lock
  (`ctl/server.lock`). Thus `root commit` does not see the mount. Do not run
  `root commit` on such a store while it is mounted.
- Each ref is one record in the store: a branch in the space `branch/`, a tag
  or a pin in the space `name/`. A commit changes only the record of its
  branch. The code has no limit on the number of refs. `root list` and
  `pin list` read every ref and keep the list in memory. The design of refs is in
  [docs/design/refs.md](../design/refs.md).
- `root list` shows a branch as `mounted` while a writer has the lease of the
  branch. A writable mount has the lease. A mount of a tag or a pin and a
  `--read-only` mount take no lease. Thus `root list` does not show them as
  `mounted`. A writer that died shows as `mounted` until an open of the
  branch, a command or the collector ends its lease. See
  [docs/user/roots.md](roots.md).
- Refs are made and removed with `slicefs root` and `slicefs pin`, also
  while the store is mounted. Only `root commit` goes through the mount. The
  other commands change the names in the store (see
  [docs/user/roots.md](roots.md)). A mount opens one ref: the one
  that `--root <ref>` names, or the branch of this host (`--branch NAME` names
  another), or a new temporary branch at the commit of
  `--commit <hash> --temp`. A branch and a temporary branch mount writable. A tag or a pin
  mounts read-only. A mount has one writable root at most. More writable roots
  per mount are a design only
  ([#86](https://github.com/o2alexanderfedin/slicefs/issues/86)).
- On a mounted store, one thread of the mount runs the `root commit`
  requests, one at a time. A `pin add` or a `--commit <hash> --temp` mount of
  a commit that is not the head of its ref reads the whole state of that
  commit first. See [docs/user/roots.md](roots.md).
- A `--commit <hash> --temp` mount makes a temporary branch. Its end time is
  24 h after the start of that mount. A clean unmount deletes it. A mount that
  does not end cleanly leaves it. The expiry pass then deletes it after its end
  time. Two conditions apply: no live writer has it, and the clock is not
  behind the newest ref of the store. No option changes that time. See [docs/user/roots.md](roots.md).

The other limits (inode numbers, metadata entries, store header, tree
nodes) are in [docs/design/limits.md](../design/limits.md).

### Waits under load

A write, a `flush` (`close`), an `fsync`, a commit and the replay of the write log can wait for the store. A wait continues while the store makes progress. A pack upload that ends is progress. A pack write that returns is also progress. A wait ends with an error when the store makes no progress for `mount.stall_limit`. The range of this key is 1 to 66. The default is 60 s. See [the keys of the configuration](config.md#the-keys). SliceFS cannot put some requests aside (for example a truncate). Such a request can wait up to about 120 s. A write that meets the dirty budget (see "Memory (mount options)") waits 200 ms at most. Then it stores its own data. This is not an error.

These errors can end a write, a `flush`, an `fsync`, a release or a commit:

| Error | When |
|---|---|
| `EIO` | A wait ended at the stall limit with no progress. The store gave an error. The disk is full (SliceFS does not return `ENOSPC`). The mount is failed, for example because the lease of the branch was lost. The first stop signal or the unmount ended the wait. This is also true for a wait for a free upload slot. Then SliceFS did not confirm the data of that request, but the data of earlier writes stays for the final commit. A parked request was still busy at the unmount. `flush` and `fsync` give `EIO` for each error. |
| `EROFS` | The mount is read-only. |
| `EBADF` | The handle is not open for writing. |
| `EFBIG` | The offset plus the length is more than 1 TiB. |
| `ENOTCONN`, `ECONNABORTED` | The kernel gives these errors, not SliceFS. They occur after the daemon ended or the connection was aborted. A new request gets `ENOTCONN`. A request in flight gets `ECONNABORTED`. |

A release on a busy store does not fail. No error number means only "busy". A busy store makes the caller wait. SliceFS never returns `EAGAIN`, `EBUSY` or `ETIMEDOUT` for a busy store. To see how many times each wait gave up, read the live counters of [`slicefs stats`](README.md#look-at-a-store-slicefs-stats).

A slow link has a floor (issue [#734](https://github.com/o2alexanderfedin/slicefs/issues/734)). One whole pack upload must end within `mount.stall_limit`. With the default chunk profile, a pack of many objects holds 32 MiB at most (`Tuning::pack_bytes`). With a profile of larger chunks, a pack holds 4 times the largest chunk at most, but not more than 64 MiB. A pack of one large chunk has the size of that chunk. With the default limit of 60 s, a full pack of 32 MiB needs a link of about 550 KiB/s (32 MiB / 60 s). A pack of 64 MiB needs about 1.1 MiB/s. On a slower link, no pack upload ends within the limit. Then a request of a mount fails with `EIO`, and `slicefs seed` stops with the busy error of the store. Other waits for a free upload slot also end at this limit. These waits are the waits of the flusher, a commit, the replay of the write log and the collector. After the first stop signal or the unmount, the waits of the final commit have a higher floor. They end when no pack upload ends for `mount.unmount_limit` (default 5 s), if that value is less than `mount.stall_limit`. Then a full pack of 32 MiB needs about 6.4 MiB/s (32 MiB / 5 s). On a slower store, the final commit gives up. With a write log, the mount keeps the log and exits with code 75. With `no-wal`, the bytes of the open files that were not stored are lost, and the mount exits with code 1. For such a store, set a larger `mount.unmount_limit`.

If a store is stuck, use these ways, in this order:

1. Wait. Each wait ends at most `mount.stall_limit` after the last progress.
2. Send the first stop signal (`SIGTERM`, `SIGINT` or `SIGHUP`). Most waits end at once. Then the unmount tries for `mount.unmount_limit` (default 5 s), plus 2 s for the step after the limit. The wait for a free upload slot also ends within one second for these callers: a request (it gets `EIO`), the flusher, a commit of the timer, `slicefs root commit`, and the replay of a mount that joins a store process. The locked step of a write (see `write.step_fallback` in [config.md](config.md#the-keys)) is one of these cases. The final commit does not stop at the signal. The waits of the unmount for the store (`sync`, `flush` and `close`) also do not stop at the signal. These waits end when no pack upload ends for `mount.unmount_limit`, if that value is less than `mount.stall_limit`. Thus the whole stop can take more time than `mount.unmount_limit`: first the unmount wait, then the final commit. The close of the store also waits for each backend call that runs (up to 120 s on S3). The key does not limit that wait.
3. Send a second signal. The process ends at once, and it makes no final commit. The next mount replays the write log.
4. Run `slicefs unmount <mountpoint>` (see [Unmount](README.md#unmount-slicefs-unmount)).
5. On Linux, run `umount -f <mountpoint>`. This works only while the mount is still attached (not after a lazy unmount).
6. On Linux, abort the FUSE connection as root. The folder `/sys/fs/fuse/connections/<n>` has a file `abort`. The number `<n>` is the device number of the mount point (`stat -c %d <mountpoint>`). If the folder is empty, first mount `fusectl` (`mount -t fusectl none /sys/fs/fuse/connections`). Write `1` to the file `abort`. Then all waiting requests and all new requests fail with an error.
7. Wait for the pool watchdog. It acts by itself. When the request queue stays full with no progress for 200 s, the daemon ends itself. Then the mount gives `ENOTCONN` until you unmount it (`umount -l` on Linux). The write log replays at the next mount.

## Platforms

| Platform | Status |
|---|---|
| Linux | Supported, with libfuse. The default workers: half the CPUs, at least 1 and at most 8. |
| macOS | Supported, with FUSE-T 1.2.x on its FSKit backend only (macOS 26 or later; FUSE-T 1.2.0 or later). There is no SMB and no NFS backend. The default workers: half the CPUs, at least 1 and at most 4. |
| Windows | Not supported |

## Scrub

`slicefs scrub` checks objects reachable from the live root and current refs
and lists affected files; it does not scan every physical pack or copy. See [Check a store with scrub](scrub.md).

## Known issues

- [#170](https://github.com/o2alexanderfedin/slicefs/issues/170): a store
  is busy when its upload slots stay full and no pack upload ends for
  `mount.stall_limit` (default 60 s). For example, a pack upload does not end
  on a disk that stops. [Waits under load](#waits-under-load) tells what a
  wait is, which errors can end it, and how to leave a stuck store. The first
  try of a write, a `flush` (`close`), an `fsync` or a release can wait up to
  10 s for a free upload slot on its own thread. This wait does not cause the
  request to fail.
  After that, the request is parked (put aside; this came with
  [#174](https://github.com/o2alexanderfedin/slicefs/issues/174), which is closed). Its thread continues with
  other requests. This is also true with 1 worker. One
  retry thread tries the parked request again. Writes to one file keep their
  order. The parked data is limited to 8 MiB. At unmount, the daemon gives
  each parked request one last try. If the store is still busy, that request
  fails with `EIO`. The first stop signal (`SIGTERM`, `SIGINT` or `SIGHUP`)
  does the same before the unmount. From that signal on, a write, a `flush`
  or an `fsync` that meets a busy store fails with `EIO`, and SliceFS does
  not try it again. This applies to each mount of the store process. It also
  applies while the mount still serves other requests. The journal of the write log has no
  write-behind. On a slow disk, the kernel can keep many unsynced bytes of the
  journal. The next sync then waits for all of them. A release on a busy
  store does not fail. SliceFS stores the file later, and no data is lost.
  The replay of the write log at the mount start waits while the store makes
  progress. A commit tries again while the store makes progress. When the
  store makes no progress for `mount.stall_limit`, `slicefs root commit` and
  the mount exit with code 75, and the write log stays. On a busy store, the
  unmount first tries again while the store makes progress. An unmount that
  cannot store an open file makes no final commit when the write log keeps
  the requests, and the next mount replays the log. When the unmount gave up
  on a busy store, the mount exits with code 75. Before v2.9.2, the final
  commit covered the log, and the bytes of the file were lost
  ([#846](https://github.com/o2alexanderfedin/slicefs/issues/846)).
- [#734](https://github.com/o2alexanderfedin/slicefs/issues/734): a slow
  link has a floor. One whole pack upload must end within
  `mount.stall_limit`. [Waits under load](#waits-under-load) has the sizes and
  the rates.
- [#166](https://github.com/o2alexanderfedin/slicefs/issues/166): in a
  container or a systemd unit with a low memory limit, the daemon can be
  stopped by the OOM killer. The defaults do not read that limit.
- [#786](https://github.com/o2alexanderfedin/slicefs/issues/786): on macOS
  with FSKit, a busy mount may remain mounted after the mount processes
  exit. The final-commit remount check was not reached in the failed CI case.
- [#555](https://github.com/o2alexanderfedin/slicefs/issues/555): a
  writable mount refuses a new name that is not UTF-8 (see "Files and
  names" above).
- [#547](https://github.com/o2alexanderfedin/slicefs/issues/547): the open
  of a mount on S3 reads the store header 5 times. Each header read also
  reads the pack list of the header commit (one more GET). A tag mount
  copies its snapshot object with one GET only if it fits the whole-copy
  threshold (64 MiB by default). Larger snapshots use ranged reads of
  roots and needed pages; reads of other objects count separately.
- A seed keeps its sort files and its hard-link map in the scratch folder
  `slicefs-seed` in the temporary folder of the system. Where that folder is
  in RAM (tmpfs), these files stay in RAM. On a host with many users, the
  first user makes the folder. A seed of another user that needs the folder
  can then fail with a permission error. Nothing removes the files that a
  crash leaves there. A `--tar-view` build uses a new folder for each run
  and removes it at the end.
- A repeat of `seed` or `import` with the name of a tag reads all of the
  source again and computes its tree, because it must know the tree. It
  writes nothing into the store. While it runs, it keeps the metadata nodes
  of the tree as files in a new folder in the temporary folder of the
  system. Each run makes its own folder, with mode 0700. The repeat removes
  that folder at the end, also after an error. If you kill a repeat (for
  example with `kill -9`), the folder stays. If the temporary folder is in
  RAM (tmpfs), these files stay in RAM until you remove the folder.
- [#566](https://github.com/o2alexanderfedin/slicefs/issues/566) describes an
  older seed measurement with a fresh zstd context per put. Current builds
  reuse pooled compression contexts for small objects by default (see
  [config.md](config.md)); large objects use a separate shared-buffer path.
  The old measurement is not a current estimate of seed scaling.
- [#557](https://github.com/o2alexanderfedin/slicefs/issues/557) and
  [#569](https://github.com/o2alexanderfedin/slicefs/issues/569): some lists
  get larger with the count of packs in the store: the packs of a snapshot
  build, the list of all packs of a collector round, and the pack table of a
  reader. The pack list of a commit has no such limit: it is stored in
  pages.
- GC keeps a bad object while a file or a ref uses it. Delete the files that
  use it first. See "What to do after damage" in
  [scrub.md](scrub.md#what-to-do-after-damage).

