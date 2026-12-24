# Refs, leases, holds and journals

This page explains how the parts of a SliceFS store fit together: refs, writer leases, reader holds, local journals, and the rules that keep data from cleanup. The commands are in [roots.md](roots.md). The storage format of refs is in [refs.md](../design/refs.md). The proof of the lease protocol is in [storage-many-writers.md](../design/storage-many-writers.md).

## Refs

A ref is a name for one commit. SliceFS names are engine names (names of the store engine).

- A branch has one record in the space `branch/`. The record holds the head commit and the lease of the writer.
- A tag has one record in the space `name/`. A tag is made once. Its commit does not change. `root commit --snapshot`, `root clone --kind tag`, `slicefs seed` and `slicefs import` make tags. `slicefs seed` and `slicefs import` never make a branch.
- A pin is a tag with the name `pin/<uuid>`. A pin can have an end time.
- A temp branch is a branch with the name `tmp/<uuid>` and an end time.
- The prefix `sys/` is for the store itself (the format tag and the marker of a rehash). A user cannot make a name with `pin/`, `tmp/` or `sys/` at the start.

A mount writes the branch that is named after the host. There is no default branch. Use `--branch` to name another branch.

## Writer leases

Only one writer can have a branch at a time. The lease of the writer is a part of the branch record.

- The mount renews the lease every `renew` time. The default is 30 seconds.
- A lease that does not change for `expire` time counts as dead. The default is 15 minutes.
- A process that waits for a branch looks at the record every `poll` time. The default is 2 seconds.

A user can see three events:

| Event | What the mount prints |
|---|---|
| The branch is busy | `branch <name> is held by a live writer; use --branch to mount another branch, or stop that mount` |
| The mount waits for the old writer | `branch <name> is held by writer <id>; waiting up to <time> for it to renew (waited <time>); if that process is dead, use --force-takeover` |
| The lease is lost | `lease of branch <name> lost: another writer took it; new writes fail with EIO; unmount this mount` |

After a lost lease, reads of committed data go on, and every new write fails with `EIO`.

The option `--force-takeover` takes the branch at once, with no wait. It prints `--force-takeover: taking branch <name> from writer <id>; that writer loses the data that no commit has`. Use it only when you know that the old writer is dead. If the old writer is alive, it loses the data that no commit has, and its next commit fails.

### Takeover of your own branch after a crash

At open, the new writer compares the proof in the old lease with its own proof. The proof is a set of keyed one-way digests (BLAKE3). The store has no raw machine id, boot id, device number or inode number, and a log has none either. Each digest has the store id and the branch name as salt. So a digest of one store does not link to a digest of another store.

| Case | What the open does | Code | Test |
|---|---|---|---|
| The old writer ended on this machine, in the same boot, and the journal lock is free | It takes the branch at once. It needs no machine id. | `judge` in `liveness.rs` | `a_dead_writer_of_the_same_kernel_and_lock_is_taken_at_once`, `a_remount_after_a_kill_needs_no_machine_id` |
| The old writer is alive on this machine (it holds the journal lock) | The open fails at once with the busy text. | `DirHome::lock` in `branch_log.rs` | `a_live_writer_is_busy_at_once_on_the_same_host`, `a_busy_branch_gives_the_busy_message_at_once` |
| The machine restarted (the machine id is the same, the boot id is not) | The open looks at the record for one `renew` and one `poll` (32 seconds with the defaults). If the record does not change, it takes the branch. | `proven_dead` in `writer.rs` | `a_restart_waits_one_renew_then_takes_over`, `a_restart_with_a_configured_machine_id_is_taken_after_one_renew` |
| The record changes in that look (a live writer, for example a clone with the same machine id) | The open fails with the busy text. It never takes the branch. | `proven_dead` in `writer.rs` | `a_live_clone_with_the_same_machine_id_is_not_evicted` |
| The journal folder is a copy (another path on the same machine) | The open waits for `expire`. If the original writer is alive, its record changes, and the open fails with the busy text. | `judge` in `liveness.rs` | `a_copied_journal_folder_waits_for_expire`, `a_copied_store_does_not_take_over_at_once` |
| Another machine, or no proof (no store id, no boot id, a machine id on one side only) | The open waits for `expire`, unless the record changes. | `take_branch` in `writer.rs` | `another_machine_waits_for_expire`, `a_missing_boot_id_waits_for_expire`, `a_machine_id_on_one_side_only_waits_for_expire`, `no_store_id_waits_for_expire` |
| The old writer is hung (stopped, but not ended) | The open fails at once with the busy text, also after `expire`, because the hung writer holds the journal lock. | `DirHome::lock` in `branch_log.rs` | `a_stopped_writer_stays_busy` |

The system gives the machine id. On Linux it is in `/etc/machine-id` (or `/var/lib/dbus/machine-id`). On macOS it is the platform UUID. A machine with no system id can get one from a file. Use the global option `--machine-id-file`, or the variable `SLICEFS_MACHINE_ID_FILE`. The option wins over the variable, and the system id wins over both. The file holds 32 hex digits. It must be outside the store and outside the journal folder. The page [machine-id.md](machine-id.md) has the details. Without a machine id, only the first two rows work. After a restart of the machine, the open waits for `expire`.

The journal lock is a `flock` on a file of the journal folder. The folder must be on a local file system of this machine. The help of `--local-dir` says that `flock` over NFS or SMB is not reliable.

### Dead leases and the commands

`root keep`, `root delete` and the expiry pass (see [roots.md](roots.md)) use the same rule as the open. They take the journal lock. They end a lease that the proof shows dead (the first row, or the third row after the look). They treat any other lease as live. A killed temp mount on this machine does not block them.

`root list` only reads the record. A dead lease shows as a writer and as `mounted` until an open, a command or the collector ends it.

A lease of another machine, or a lease with no proof, blocks `root keep` and `root delete` with `is held by a writer (a mount): unmount it first`. The collector ends such a lease after it did not change for `expire`.

## Reader holds

A mount of a tag or a pin, and each command that reads a commit, holds the commit. The hold is a lease record in the space `lease/`.

- In a mount, a thread renews the hold every `renew` time, as it does for the lease of a branch.
- The collector keeps the commit while the hold lives. A hold keeps the commit also after the tag is deleted.
- If the hold is lost, a read fails with an error. It never gives wrong data. The mount prints `the hold on <name> is lost: reads of data that the collector freed fail with an error; unmount this mount`.

## Local journals

The journal of a branch is the directory `<branch>.journal` and the lock file `<branch>.lock` on this machine. Their folder is:

- Without `--local-dir`: the folder `local` in the store folder. An S3 store has no store folder, so it needs `--local-dir`.
- With `--local-dir DIR`: the subfolder `store-<digest>` of `DIR`. The digest is a keyed digest of the place of the store (the path, or the S3 server, bucket and prefix). Thus one `DIR` can serve many stores, and the stores share no file. If `DIR` is the folder `local` of the store, there is no subfolder.

- The mount writes each request to the journal at once (the default `--wal-strategy` is `per-op`). A call of `fsync` or a commit makes it survive a power loss.
- The next mount of the branch replays the requests that no commit covers.
- If another machine had the branch in between, the journal is set aside and not replayed.
- If the disk is lost, the branch is at its last commit.

## What keeps data from cleanup

The collector frees a pack when no root reaches it. The roots are:

| Root | What it keeps |
|---|---|
| A live tag | Its commit. A pin is a tag, so a pin keeps its commit. |
| A branch | Its head commit. |
| A lease | The commits that it holds (a reader), and the packs that it saves (a writer). A writer that makes a branch, a tag or a pin from an older commit pins each object of that commit, so it saves the packs of the commit. |
| A tag that a writer publishes now | Its commit, until the tag is made. |

A commit keeps its tree, and its tar view when it has one (`seed --tar-view`, `import --tar-view`). A commit also names the packs that hold its objects: a plain commit through a pack-list object, a tag with a snapshot object through that object. The collector keeps these objects while the commit lives. A `seed` and an `import` renew their lease while they run, so a long seed keeps its packs. A `seed` or an `import` whose name is a live tag takes no lease, because it writes nothing.

The collector does not follow commit parents. A parent that no ref holds is freed. `root log` then prints `older commits were removed by the collector`.

A delete of a branch or a tag leaves a tombstone (a record of 24 bytes). The tombstone keeps no data. The name stays taken until a collector removes the tombstone. A collector can remove it when these conditions are true:

- Each writer that was alive when the collector first saw the tombstone is now dead or closed.
- The grace time is over on the clock of that one collector process. The default is 24 hours. These conditions are the same for branch names and tag names.
- The backend supports safe version-conditional deletion. GC retains a tombstone if the backend reports this operation as unsupported.

A new `slicefs gc` process starts the count again. So a run of `slicefs gc` frees a name only in one of two cases. You give a shorter time with `--name-grace SECS`. Or the process runs long (use `--for SECS`).

A collector runs in two ways:

- `slicefs gc <store>` runs rounds until a round does nothing. It takes no store lock, so it runs beside mounts.
- A writable mount runs a collector thread every `--gc-interval` seconds. The default is 0 (off).
