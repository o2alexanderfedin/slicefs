# Status, crash guarantees and limits

This page tells you what SliceFS promises today, what it does not promise,
and the limits of a store. The design source of the limits is
[docs/design/limits.md](../design/limits.md).

## Status

- SliceFS is a preview. The store format can change until the format
  freeze ([#156](https://github.com/o2alexanderfedin/slicefs/issues/156)).
- There is no backward compatibility of stores. This release reads and
  writes store format 9 only. It refuses a store of an older format and
  changes nothing in it. See [Upgrade a store](upgrade.md).
- There is no migration tool yet
  ([#155](https://github.com/o2alexanderfedin/slicefs/issues/155)). Keep a
  copy of your files outside the store.

## Crash guarantees

### What fsync promises

- `fsync` returns only after the write log is synced up to the time of the
  call. Then every change before the call is on the disk, and the metadata
  too. This is true for all files, not only for the file of the
  `fsync`. `fsyncdir` and a commit also sync the log.
- On macOS, a sync uses `F_FULLFSYNC`. A plain `fsync` on macOS does
  not flush the drive cache.

### What a crash can lose

The default log mode is `per-op` (`slicefs mount --wal-strategy`).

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

1. The mount loads the last committed root and the ref that owns the write log
   after it (the owner of that root). This is the ref that the crashed mount
   used, not the ref that the new mount was asked to open.
2. It runs again, in order, each log record after that root.
3. It stops at the first record with a bad CRC, a short read or a gap in
   the record numbers (a cut last record). The records before it are kept.
4. If a record does not apply, the mount stops with an error that names
   the record. Nothing is lost with no message.
5. It commits the replayed state to that ref. Then it opens the ref that was asked
   for. The write log is then empty. It prints `Replayed <n> request(s) from the
   write log of ref <id> (<m> skipped).`

A mount can be killed with `kill -9`. The next mount of the same branch on the same machine then takes the branch at once. It does not wait. A machine can restart. If the machine has an id, the next mount takes the branch after one renew time (about 32 s). See [The machine id](machine-id.md).

### What the crash tests check

The crash tests run a live mount on Linux in Docker, with the default
settings. Four processes change the files at the same
time. They use create, write in place, append, truncate, rename, unlink, mkdir,
rmdir and fsync. At the same time, a ref actor (a test process) runs ref and pin commands
through the mount: `root create`, `root clone` (a branch or a tag),
`root delete`, `root commit -m` (half of them with `--snapshot`),
`pin add --ref main`, `pin add <hash>` and `pin rm`. Then the test stops the
daemon at a random time. In half of the rounds of the `kill` mode, the
test first waits (at most 20 s) for a `root clone`, `root commit`,
`root commit --snapshot`, `pin add` or `pin rm` (one kind per round). It
then stops the daemon while the mount runs that command. The test does not wait for
`root create` or `root delete`. After the remount, it checks:

- Each change before the last `fsync` reply is there.
- There is no file, size or byte that a process did not make.
- Each ref that a command made and acknowledged is there, with its name,
  kind and commit. Each acknowledged `root commit` is the commit of
  `main` at the crash, or an ancestor of it. The test follows the history
  of `main` in the store. After a commit that a GC freed, the test follows the
  parent links that the mount writes to its log for each commit.
- No ref that a command removed and acknowledged comes back.
- `slicefs root log` reads every ref.
- One tag or pin of the ref actor mounts read-only, and its root lists.
- `slicefs scrub` exits 0 and reports `clean`.

Two modes:

- `kill`: `kill -9` of the daemon.
- `stop`: `docker kill` of the whole container.

Results on a Mac with OrbStack (Docker, 32 CPUs), on a store of format 9,
with the ref actor:

| Run | Build | Result | Time | Rounds with a stop during a ref command |
|---|---|---|---|---|
| `crash kill`, 20 rounds | 2026-12-01, before the Phase 36 review fixes | PASS | 813 s | 8 of 20 |
| `crash stop`, 5 rounds | 2026-12-01, before the Phase 36 review fixes | PASS | 374 s | - |
| `crash kill`, 10 rounds | 2026-12-02, `bb5ca82` | PASS | 441 s | 5 of 10 |
| `crash stop`, 3 rounds | 2026-12-02, `bb5ca82` | PASS | 247 s | - |

The runs before the review fixes did not have all of the checks above.
The parent links in the mount log and the freeze of the ref actor before
the stop came with the fixes. In the 20-round `kill` run, the test stopped
each of the five kinds of command that it waits for at least once while
the command ran: `root clone` (2), `root commit` (2), `root commit --snapshot` (1),
`pin add` (1) and `pin rm` (2). In the 10-round `kill` run on `bb5ca82`,
the stops came during `root clone` (a tag), `root commit`,
`root commit --snapshot`, `pin add --ref` and `pin rm`, one each.
CI runs 50 rounds of each mode on the
`main` branch and on `ci/` branches.

The soak test runs the same load for a long time, with a clean unmount and a
check every 600 s. It reads the peak memory of the daemon (VmHWM):

- A soak of 2 hours (12 cycles, 7231 s, GitHub `ubuntu-latest` runner,
  2026-11-29, an older store format before format 9, no ref actor) passes.
  The peak memory of the daemon per cycle was 68 to
  88 MiB (first 76, last 82). This is below the cap of 512 MiB.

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
| Size of one file | 1 TiB. A write or a truncate past it fails with `EFBIG`. |
| Chunk sizes (FastCDC) | 4/8/32 KiB (minimum, average, maximum) by default. `slicefs seed --chunk-profile` sets other sizes for a new store. A store keeps its sizes for its life. |
| Length of one name | 255 bytes |
| Length of one xattr name | 1 to 255 bytes |

### Memory (mount options)

| Option | Default | What it limits |
|---|---|---|
| `--dirty-budget` | `64M` | Data written but not stored yet, of all open files together. At least `4M`. |
| `--dirty-limit` | `32M`, or `--dirty-budget` if that is less | The same, for one file that is changed in place. Not above `--dirty-budget`. |
| `--meta-cache-size` | `64M` | The node cache of the metadata trees. A small cache makes the reads of metadata slower. It does not change a result. |
| `--workers` | Linux: half the CPUs, at least 1 and at most 8. macOS: 1. | Request worker threads. Each worker adds some memory. |

- A file that is written from start to end (a stream) can also hold
  writes that come out of order. The limit is a fixed window of 64 MiB. The
  `--dirty-limit` value does not change this window.
- `--cache-size` is accepted and has no effect.
- The default limits do not change with the memory limit of a container
  ([#166](https://github.com/o2alexanderfedin/slicefs/issues/166)).

More about these options: "Dirty data", "Metadata cache" and "Request
workers" in the [README](../../README.md#dirty-data-mount-options).

### Mounts and refs

- One mount per store at a time on one machine
  ([#92](https://github.com/o2alexanderfedin/slicefs/issues/92)). A second
  mount of the same store on the same machine is refused while a mount runs.
  The lock is a `flock` on the file `ctl/mounted.lock`. On all machines, the
  lease of the branch is the only fence of a writer. A second writer of the
  same branch is refused with the busy text of the lease. There is one exception.
  A store that this release can only read (it has a `ro_compat` flag that this
  release does not know) mounts read-only with a shared `flock` on the store
  folder. Thus two such mounts can run at the same time. A file system with no
  `flock` gives no lock.
  On such a file system, a mount takes no `mounted.lock` and no server lock
  (`ctl/server.lock`). Thus a root or pin command does not see the mount.
  The command runs on the store next to the mount. Do not run root or pin commands on
  such a store while it is mounted.
- The ref registry (branches, tags, pins) is held whole in RAM and written
  whole in every commit. The soft limit is 10,000 refs. It was measured with
  10,000 refs that have short names: the registry is about 769 KB (about
  77 bytes for each ref), and a commit takes 95 to 104 ms (85 ms with 1
  ref). The hard caps are 16,384 refs and a 32 MiB registry. On a mounted
  store, `root list` and `pin list` get the refs from the mount as raw bytes
  in a file (`ctl/<id>.res.bin`). For this, the mount holds at most about
  two copies of the registry (64 MiB at the cap). The command holds the
  bytes and the refs that it reads from them. A GC with 10,000 refs on
  commits that share one 1,000,000-file state marks in 11.24 s (3.95 s with
  1 ref). The files of that state share their content, so this is the time
  of the tree walk. These numbers are from a Mac with an Intel CPU. The cost of fsync is different
  on Linux. See [docs/research/ref-scale.md](../research/ref-scale.md). The
  design of commits, refs and the registry is in
  [docs/design/registry.md](../design/registry.md).
- A writable mount holds the lock `roots/<id>.lock` of its ref. Thus `root
  list` shows it as `mounted`. A read-only mount makes no lock file. It holds
  that lock only when the file already exists. If not, `root list` shows it as
  not mounted. See [docs/user/roots.md](roots.md).
- Refs are made and removed with `slicefs root` and `slicefs pin`, also
  while the store is mounted. The mount then runs the command (see
  [docs/user/roots.md](roots.md)). A mount opens one ref: the one
  that `--root <ref>` names, or the default branch, or a new temporary
  branch at the commit of `--commit <hash> --temp`. A branch and a
  temporary branch mount writable. A tag or a pin mounts read-only. A store has one mount at a time and
  one writable root. More writable roots per mount are a
  design only
  ([#86](https://github.com/o2alexanderfedin/slicefs/issues/86)).
- On a mounted store, one thread of the mount runs the root and pin
  commands, one at a time. The longest one is `pin add` of a hash that no
  ref names. It reads the whole state of that commit. See
  [docs/user/roots.md](roots.md).
- A mount that does not end cleanly leaves a temporary branch. That branch
  ends 24 h after the start of the next writable mount whose clock is not
  behind the newest time in the store. No option
  changes that time. See [docs/user/roots.md](roots.md).

The other limits (inode numbers, metadata entries, store header, tree
nodes) are in [docs/design/limits.md](../design/limits.md).

## Platforms

| Platform | Status |
|---|---|
| Linux | Supported, with libfuse. The default workers: half the CPUs, at least 1 and at most 8. |
| macOS | Supported, with FUSE-T 1.2.x on its FSKit backend only (macOS 26 or later; FUSE-T 1.2.0 or later). There is no SMB and no NFS backend. The default workers: 1. |
| Windows | Not supported |

## Scrub

`slicefs scrub` checks each stored object and lists the files that a bad
object damages. See [Check a store with scrub](scrub.md).

## Known issues

- [#170](https://github.com/o2alexanderfedin/slicefs/issues/170) and
  [#174](https://github.com/o2alexanderfedin/slicefs/issues/174): on a busy
  store (a pack sync or seal that does not end in 10 s, for example on a
  disk that stops), a write, a
  `flush` (`close`) and an `fsync` wait and try again for up to 60 s. Then
  they fail with `EIO`. On Linux the write log syncs in the background
  every 8 MiB. It keeps at most about 24 MiB unsynced (plus, after each
  commit, the bytes that the commit logs again: at most the dirty budget).
  Thus a sync waits for at most that much of it, and writers wait at the
  speed of the disk. With
  a disk limited to 40 MB/s and 4 writers, no store wait ended in a busy
  error. A slower disk can still make the store busy (see "Write-behind" in
  [docs/design/write-log.md](../design/write-log.md)). On macOS the write
  log has no write-behind. A release or a commit that meets a busy store loses
  no data. The file stays in memory and in the write log, and a later
  commit stores it. The write
  waits on its worker. Thus with 1 worker (the macOS default) the mount can
  give no answer for about 70 s. On a disk that stops, the daemon can stop.
  The mount then gives `ENOTCONN`.
- [#166](https://github.com/o2alexanderfedin/slicefs/issues/166): in a
  container or a systemd unit with a low memory limit, the daemon can be
  stopped by the OOM killer. The defaults do not read that limit.
- [#141](https://github.com/o2alexanderfedin/slicefs/issues/141): an index
  merge after a pause of 5 s can rewrite GBs of index data on a very large
  store. New writes do not stop it.
- [#92](https://github.com/o2alexanderfedin/slicefs/issues/92): one mount
  per store at a time.
- GC keeps a bad object while a file or a ref uses it. GC can also
  copy the bad record to a new pack. Delete the files that use it first. See "What to do after damage" in
  [scrub.md](scrub.md#what-to-do-after-damage).

