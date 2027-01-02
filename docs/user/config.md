# Configuration: flags, variables and a file

You can give a setting of SliceFS in three ways: as a flag, as an environment variable, or as a key in a configuration file. This page tells you how to use the file and the variables, which keys there are, and which value wins.

## The order of precedence

SliceFS uses the first value that it finds in this order:

1. A flag on the command line, for example `--commit-interval 40`.
2. An environment variable, for example `SLICEFS_MOUNT_COMMIT_INTERVAL=20`.
3. A key in the file of `--config`, for example `commit_interval = 10` in the table `[mount]`.
4. The default of the flag.

A flag wins only when you type it. The default of a flag does not override the file. Example: the file sets `commit_interval = 10`, and you do not type `--commit-interval`. The mount then commits every 10 seconds, not every 30 seconds.

## The file

Give the file with the global option `--config FILE`:

```sh
slicefs --config /etc/slicefs/slicefs.toml mount /mnt/data --store /srv/store
```

The file is TOML (a text format of keys and values). The keys of the host and of the branch are at the top. The other keys are in the tables `[s3]`, `[mount]`, `[write]` and `[gc]`.

```toml
branch = "build-07"
local_dir = "/var/lib/slicefs"

[s3]
endpoint = "http://127.0.0.1:7070"
path_style = true

[mount]
commit_interval = 10
compression = "zstd:6"
dirty_budget = "128M"

[gc]
name_grace = 3600
```

Each value is a string, a whole number, `true` or `false`. SliceFS reads a value with the same rules as the value of its flag. For example, `dirty_budget = "128M"` is the same as `--dirty-budget 128M`, and `compression = "zstd:6"` is the same as `--compression zstd:6`.

SliceFS reads the file only when you give `--config`. It does not look for a file in a default place.

## The environment variables

The name of a variable is `SLICEFS_` and the name of the key in upper case, with `_` in place of `.`. For example, the key `mount.commit_interval` has the variable `SLICEFS_MOUNT_COMMIT_INTERVAL`.

- As configuration, SliceFS reads only the variables of the keys in the table below. It ignores all other `SLICEFS_*` variables as configuration. `SLICEFS_FUSE_TRACE` is not a key: this variable turns on the FUSE trace of a mount (see [The FUSE trace](reporting-bugs.md#the-fuse-trace)).
- A variable of a key with an empty value has no effect. (This rule applies only to the variables of keys. It does not apply to `SLICEFS_FUSE_TRACE`.)
- A variable of an on/off key takes `true` or `false`.

## The keys

| Key | Environment variable | Flag | Default |
|---|---|---|---|
| `branch` | `SLICEFS_BRANCH` | `--branch` | the host name |
| `local_dir` | `SLICEFS_LOCAL_DIR` | `--local-dir` | `local` in the store directory |
| `machine_id_file` | `SLICEFS_MACHINE_ID_FILE` | `--machine-id-file` | none |
| `run_dir` | `SLICEFS_RUN_DIR` | none | `$XDG_STATE_HOME/slicefs`, else `$HOME/.local/state/slicefs` |
| `pools` | `SLICEFS_POOLS` | `--pools` | `true` |
| `s3.endpoint` | `SLICEFS_S3_ENDPOINT` | `--s3-endpoint` | AWS |
| `s3.region` | `SLICEFS_S3_REGION` | `--s3-region` | the AWS chain |
| `s3.path_style` | `SLICEFS_S3_PATH_STYLE` | `--s3-path-style` | `false` |
| `s3.allow_http` | `SLICEFS_S3_ALLOW_HTTP` | `--s3-allow-http` | `false` |
| `s3.ca_file` | `SLICEFS_S3_CA_FILE` | `--s3-ca-file` | none |
| `mount.noatime` | `SLICEFS_MOUNT_NOATIME` | `--noatime` | `true` |
| `mount.allow_other` | `SLICEFS_MOUNT_ALLOW_OTHER` | `--allow-other` | `false` |
| `mount.wal_strategy` | `SLICEFS_MOUNT_WAL_STRATEGY` | `--wal-strategy` | `per-op` |
| `mount.backend` | `SLICEFS_MOUNT_BACKEND` | `--backend` | `fskit` (macOS only; the only backend) |
| `mount.commit_interval` | `SLICEFS_MOUNT_COMMIT_INTERVAL` | `--commit-interval` | `30` |
| `mount.gc_interval` | `SLICEFS_MOUNT_GC_INTERVAL` | `--gc-interval` | `0` |
| `mount.compression` | `SLICEFS_MOUNT_COMPRESSION` | `--compression` | `zstd:3` |
| `mount.dirty_budget` | `SLICEFS_MOUNT_DIRTY_BUDGET` | `--dirty-budget` | `64M` |
| `mount.dirty_limit` | `SLICEFS_MOUNT_DIRTY_LIMIT` | `--dirty-limit` | `32M`, or the budget if that is less |
| `mount.dirty_idle` | `SLICEFS_MOUNT_DIRTY_IDLE` | `--dirty-idle` | `5` |
| `mount.dirty_expire` | `SLICEFS_MOUNT_DIRTY_EXPIRE` | `--dirty-expire` | `30` |
| `mount.meta_cache_size` | `SLICEFS_MOUNT_META_CACHE_SIZE` | `--meta-cache-size` | `64M` |
| `mount.workers` | `SLICEFS_MOUNT_WORKERS` | `--workers` | Half the CPUs: 1 to 8 on Linux, 1 to 4 on macOS |
| `mount.follow_interval` | `SLICEFS_MOUNT_FOLLOW_INTERVAL` | `--follow-interval` | `10` |
| `mount.unmount_limit` | `SLICEFS_MOUNT_UNMOUNT_LIMIT` | none | `5` |
| `mount.stall_limit` | `SLICEFS_MOUNT_STALL_LIMIT` | `--stall-limit` | `60` |
| `write.step_fallback` | `SLICEFS_WRITE_STEP_FALLBACK` | `--step-fallback` | `3` |
| `gc.grace` | `SLICEFS_GC_GRACE` | `slicefs gc --grace` | `0` |
| `gc.name_grace` | `SLICEFS_GC_NAME_GRACE` | `slicefs gc --name-grace` | `86400` |

The times are in seconds. The sizes are bytes, or a whole number with `K`, `M` or `G` (1024-based).

Some keys apply only to one command. The `mount.*` keys apply only to `slicefs mount`. The key `write.step_fallback` applies to `slicefs mount` and to the replay of a write log (at a mount start, and in `root commit`, `root clone` and `rehash`). The `gc.*` keys apply only to `slicefs gc`. SliceFS still checks all keys of the file for each command.

The flag `--noatime` can only set the value on. To set it off, use `mount.noatime = false` in the file, or `SLICEFS_MOUNT_NOATIME=false`.

The key `pools` takes `true` or `false`. With `true`, SliceFS keeps memory between requests and uses it again. This memory contains the zstd contexts (the work memory of the zstd compression) and the read buffers. SliceFS keeps a maximum of 16 idle zstd contexts of each kind. SliceFS keeps a maximum of 2 MiB of idle read buffers. With `false`, SliceFS makes a new zstd context and a new read buffer for each use. Use `false` only to compare the speed. The key does not control the decoded-chunk slot. The slot is memory that keeps the last checked chunks of a file (a maximum of 8). A chunk is one part of a file in the store. With the two values, SliceFS reads and checks a chunk one time in two cases: the chunk is larger than a read request, or a read request ends in the chunk. Then SliceFS keeps the chunk for the next read requests of that file. With `false`, the slot keeps the chunk in a new buffer. All files together keep a maximum of 64 MiB in their slots. Usually, SliceFS removes the slot of a file when the last handle of the file is closed. The two values write the same bytes to the store. Reads also give the same bytes with the two values.

The flag `--follow-interval` needs `--read-only`. The key `mount.follow_interval` applies only to a mount with `--read-only`. A writable mount ignores the key, and the key is not an error there.

The key `mount.unmount_limit` is the time in whole seconds (1 or more) that each mount of a store process has to unmount after the first SIGTERM, SIGINT or SIGHUP. If a mount is still busy at the end of this time, SliceFS writes one line that names the mount point. Then SliceFS attempts to remove the mount point (Linux: a lazy unmount; macOS: a forced unmount), stop the FUSE session and make the final commit. On macOS FSKit, a busy mount may remain mounted after the processes exit ([#786](https://github.com/o2alexanderfedin/slicefs/issues/786)); that failed test did not reach the final-commit remount check. The programs with open files in that mount get I/O errors. This key has no flag. It is a setting of the whole store. If a later mount gives a different value, the mount is refused. The key also sets a limit for the waits of the final commit for the store. These waits are the wait for a free upload slot, and the `sync`, `flush` and `close` of the store. The store of the open files at the unmount also has these waits. After the stop signal or the unmount, such a wait ends when no pack upload of the store ends for this time. This applies only when the key is less than `mount.stall_limit`. A larger value does not change these waits. While pack uploads end, the final commit continues. When it gives up, the result depends on the WAL strategy (see `mount.stall_limit` below). With `per-op`, `flush-on-fsync` or `periodic`, the write log and the lease of the branch stay, and the mount exits with code 75. With `no-wal`, the mount commits the files that are stored, and the bytes of the other open files are lost. If the final commit also gives up, all changes since the last commit are lost. Then the mount exits with code 1. The key does not limit the whole stop. After a signal, the stop is first the unmount wait (this time plus 2 s for the step after the limit), and then the final commit. With `no-wal`, the final commit can use this time one time for each open file that it cannot store. It can use this time one more time for the commit and one more time for the close. Thus, for N such files, the final commit can take about (N + 2) times this value. This key does not limit two waits. The close of the store waits for each upload that runs, also for a backend call that does not return. One call to an S3 store can take up to 120 s. A pack holds 32 MiB at most. One such pack upload must end within this time. If it does not, the wait sees no progress. At the default of 5 s, this is about 6.4 MiB/s. On a slower store, the final commit gives up as above. Then set a larger value, up to `mount.stall_limit`. On a store in a folder, the final commit is normally fast. A 10 s Docker stop timeout may suffice for a local store, but is not guaranteed. On a store at a URL (`s3://`), the final commit uploads the last pack. This can take more time. Then give the container or the service a longer stop timeout. Examples: `docker stop -t 60`, `stop_grace_period` in Docker Compose, or `TimeoutStopSec` in a systemd unit. If the outer timeout kills the process first, writes confirmed by fsync stay in the branch write log when the WAL strategy records requests (not `no-wal`). The next mount of the branch replays them. The lease of the branch stays in the store. The page [The machine id](machine-id.md) tells you when the next mount can take the branch.

The key `mount.stall_limit` is the stall limit in whole seconds. The range is 1 to 66. The default is 60. When the store makes no progress for this time, a wait for the store ends with an error (`EIO`). One pack upload that ends is one step of progress. Each step starts the time again. After a wait gives up at this limit, a later wait on the same store ends at once with the error, until a pack upload of the store ends. A pack that needs more time than the limit to upload looks like no progress. These waits use the limit:

- the wait of a writer for the step of another writer on the same file (the progress of that step also counts);
- the time of one request: a request has no fixed time limit, but it ends with `EIO` when the store makes no progress for this time;
- the wait for the commit gate (a lock that a commit holds for a short time);
- the wait of a write for space in the queue of parked (put aside) requests;
- a write, a `flush` and an `fsync` that try again on a busy store.

The first stop signal (`SIGTERM`, `SIGINT` or `SIGHUP`) or the unmount of the mount ends these waits within one second. The wait for a free upload slot also uses this limit. That wait ends with an error when the upload slots stay full and no pack upload ends for this time. A write, a `flush`, an `fsync` and a release of a mount stop this wait after 10 s. SliceFS then puts the request in the retry queue and tries it again. The request does not fail. A release replies at once, and SliceFS stores the file later. The cut of `slicefs root commit` (the short step under the commit gate) stops this wait at once at each try. After the first such stop, the next upload slot that frees stays free for the commit. Thus a later try of the cut gets a slot. The other writers keep the other upload slots. Between the tries, the commit holds no gate. The other callers do not stop after 10 s: the flusher, a commit of the timer, the commit after the replay, the final commit, a truncate, the replay of the write log and `slicefs seed` wait while pack uploads end. When no pack upload ends for this time, such a request of a mount gets `EIO`, and `slicefs seed` gets the busy error of the store. A commit and the replay of the write log try again while pack uploads end. The waits of a commit and of the unmount for uploads (`sync`, `flush` and `close` of the store) end with the busy error after this limit with no progress. After a stop, the waits of the unmount use `mount.unmount_limit` when it is less. Then `slicefs root commit` and the mount exit with code 75. The first stop signal or the unmount of the mount also ends the wait for a free upload slot within one second for these callers: a write, a `flush`, an `fsync` and a release (also a request in the retry queue), the flusher, a commit of the timer, and `slicefs root commit`. It also ends this wait for the replay of the write log of a mount that joins a store process, and for the commit after that replay. The locked step of a write (see `write.step_fallback`) is one of these cases. A request then gets `EIO`, and SliceFS does not confirm its data. The data of earlier writes stays, and the final commit stores it. The flusher and the commit of the timer keep their data for the final commit. They count no error. `slicefs root commit` gets an error that names the stop. A stopped replay keeps the write log and the lease of the branch, and that mount exits with code 1. The final commit does not stop at the signal. Its waits end when no pack upload ends for `mount.unmount_limit` (if that value is less than this limit). Else they end when no pack upload ends for this limit. Thus the final commit after the unmount can wait for a free slot while pack uploads end. Before the unmount stores the first open file, it syncs the write log. If the store of an open file at the unmount fails (this error or another store error), the result depends on the WAL (write-ahead log) strategy. With `per-op`, `flush-on-fsync` or `periodic`, the mount makes no final commit. The mount syncs the write log and exits with code 75 when the store was busy, or with code 1 for another error. Before this result, the unmount tries again while pack uploads end, also after the stop signal. The next mount of the branch replays the write log. For a store at a URL (`s3://`), the write log is in `--local-dir` of this machine: only a mount on this machine with the same `--local-dir` replays it. The lease of the branch stays in the store, as after a crash ([#849](https://github.com/o2alexanderfedin/slicefs/issues/849)). Thus a mount on another machine or with another `--local-dir` waits until the lease expires (15 minutes by default), or it needs `--force-takeover`. If such a mount takes the branch and commits first, the next mount on this machine sets the write log aside and does not replay it. Then the changes in the log are not on the branch. With `no-wal`, or after an earlier write to the write log failed, no write log can give the changes back. Then the mount stores the other open files, makes the final commit of all that is stored, and exits with code 1. The bytes that were not stored are lost, and a read of such a file can fail with an I/O error (errno 5). In each case the error names the inode and the errno of each file that was not stored. To find the file of an inode, use `find <mount point> -inum <inode>`. If the error of the replay does not clear up, each later mount stops at the same record ([#848](https://github.com/o2alexanderfedin/slicefs/issues/848)). A program that embeds SliceFS can set `Tuning::slot_stall`. When that value is not the default (60 s), the store keeps it. A program value of exactly 60 s has the same effect as no value: the store uses the value of this key. A mount refuses a value of `Tuning::slot_stall` that is 0 or more than 66 s. Then the mount stops at start, and the message names `Tuning::slot_stall` and this limit. A seed and the other calls that do not mount keep such a value. The maximum is 66 because the pool watchdog (the check that stops the daemon when the workers do not move) needs `SUBMIT_WAIT > 3 x stall_limit`. `SUBMIT_WAIT` is 200 s. A value outside 1 to 66 stops the mount at start. The message names this bound. This key is a setting of the whole store. If a later mount gives a different value, the mount is refused.

The key `write.step_fallback` sets what a write does when other requests of the same file change the file during its steps. The value is `off` or a whole number of 1 or more. 0 is refused. There is no upper limit. The default is 3. A write runs in steps. When another request of the same file changes the file during an unlocked step, SliceFS drops that step and tries it again. After this number of dropped steps in a row, the next step runs with the file locked. Nothing can drop that step. So the write finishes, unless the store has a real error. A real error keeps its errno. There is a cost: while the locked step runs, other requests of the same file wait for it. A `stat` of the file also waits. For one write, the locked part can be two reads of the file state from the store and one step. Requests for other files do not wait for this step. Only the background flusher can wait for it. While the flusher waits, a write of another file can be above the dirty budget (the maximum of data in RAM that is not stored yet, for all open files). Such a write waits for a maximum of 200 ms. Then that write stores its own data. If the stop signal comes while the locked step waits for a free upload slot, the step stops immediately. The write then gives `EIO`. Thus, the other requests of the file do not wait. With `off`, SliceFS keeps the old rule: the write ends with `EIO` after 16 dropped steps in a row. `slicefs stats` shows the counters `Steps dropped` and `Step fallbacks`. The key applies to `slicefs mount` and to the replay of a write log. The replay runs at a mount start, and in `root commit`, `root clone` and `rehash`. This key is a setting of the whole store. If a later mount gives a different value, the mount is refused.

The variable `SLICEFS_MACHINE_ID_FILE` has the same function as in earlier releases. The page [The machine id](machine-id.md) tells you when SliceFS uses this file.

The key `run_dir` is the run folder of the user. This key has no flag, and it is not a setting of a store. The run folder holds the `ctl/` folder of each store at a URL (`s3://`). SliceFS puts that `ctl/` folder in a folder whose name comes from a digest of the store location and of the S3 endpoint. Thus each mount and each command of such a store on this machine finds the same `ctl/` folder, also with a different `--local-dir`. The write logs of the branches stay in `--local-dir`. A store in a folder keeps `ctl/` in its folder. SliceFS makes the run folder and each new folder in it with mode 0700. If SliceFS cannot make the run folder, the mount stops with an error that names the folder and the key `run_dir`. If there is no `run_dir`, no `XDG_STATE_HOME` and no `HOME` (for example in a service), the `ctl/` folder of a store at a URL stays in its folder in `--local-dir`, as in v2.7.0. In that case, a mount of such a store prints a note. The value of `run_dir` must be an absolute path. With a relative path, the `ctl/` folder changes when the current folder changes. Thus SliceFS refuses a relative `run_dir`, and the error names the key. SliceFS also ignores `XDG_STATE_HOME` or `HOME` when the value is a relative path.

## Settings that are not keys

These settings are not in the file and not in the environment:

- `--hash`, `--chunk-profile` and `--boundary-salt`. These settings are fixed for the life of a store. A value in a file that you forgot must not change a store.
- The settings of one run: the store path, the mount point, `--root`, `--commit`, `--temp`, `--read-only`, `--force-takeover`, `--force`, `--cache-size`, `--json`, `gc --for`, and the options of `seed`, `rehash` and `unmount`.
- The lease times. A program that uses SliceFS as a library sets them in its code. A wrong lease time on one machine can let a collector delete data that a live writer needs.

## Errors

A bad file or a bad value stops the command before the command starts its work. The command shows one error line and exits with status 1. With `--json`, the error is one JSON object.

- An unknown key in the file is an error. The message names the key, for example `unknown key mount.comit_interval`.
- A bad value in the file is an error. The message names the key and gives the reason.
- A bad value in a variable is an error. The message names the variable and gives the reason.
- A file that SliceFS cannot read is an error. The message names the file.
- A file with a TOML syntax error is an error. The message gives the line and the column. It does not show the text of the line.
- An S3 endpoint (the URL of the S3 server) must not have a user name or a password in the URL. The message names the key `s3.endpoint`. It does not show the URL.
