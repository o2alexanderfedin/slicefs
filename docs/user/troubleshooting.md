# Troubleshooting

Find on this page the message that you see. Each section gives the message, what the message means and what to do. In a message, a word in angle brackets is a value of your system: `<store>` is the path of your store, `<mountpoint>` is the mount point, `<branch>` is a branch name, `<n>` is a number, `<name>` is the name of a feature flag, and `<release>` is a SliceFS release.

## A refused store format

This release reads and writes store format 11 only. When a command opens a store, the command checks the format of the store. A command refuses a store that it cannot read. Nothing in the store changes. See [Upgrade a store](upgrade.md) for the format policy.

### A store of an older format

```text
<store>: store format <n> is not supported: this SliceFS reads format 11, and no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).
```

```text
<store>: store format <n> in a FORMAT file is not supported: this SliceFS keeps the format in the store engine; no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).
```

An older SliceFS made the store. The second message is for a store from before the store engine: this store has a file `FORMAT` in the store directory. No tool converts the store. Mount the store with the release that made it. Copy the files out, then copy them into a new store. The steps are in [What to do with an older store](upgrade.md#what-to-do-with-an-older-store).

### A store of a newer format

```text
<store> was made by a newer SliceFS (store format <n>). This SliceFS reads store format 11 only.
```

A newer SliceFS made the store. Use that release, or a later release. For the format of a store, read [See the format of a store](upgrade.md#see-the-format-of-a-store).

### A feature that needs a newer release

```text
<store> uses the feature <name>, which needs SliceFS <release> or later. This SliceFS cannot open it.
```

The store has an `incompat` feature flag that this release does not know. Use SliceFS `<release>` or later. See [Feature flags](upgrade.md#feature-flags).

### A store that this release can only read

```text
Mounting read-only: <store> uses the feature <name>, which needs SliceFS <release> or later to write.
```

```text
<store> uses the feature <name>, which needs SliceFS <release> or later to write. This SliceFS can only read it.
```

The store has a `ro_compat` feature flag that this release does not know. A mount of the store is read-only, and the mount prints the first message. A command that writes gets the second message, and the command stops. To write to the store, use SliceFS `<release>` or later.

On such a store, the option `--hash` of a mount is refused:

```text
<store> can only be mounted read-only (feature <name> needs SliceFS <release> or later to write), so the option --hash is refused. A store has one hash for all its life.
```

### A write log that needs a newer release

```text
<store> has <n> request(s) in its write log. They must be replayed, but this SliceFS can only mount the store read-only (feature <name> needs SliceFS <release> or later). Mount it once with SliceFS <release> or later.
```

A crash of a mount left requests in the write log of the store. This release cannot replay the requests, because it can only read the store. Mount the store one time with SliceFS `<release>` or later. That mount replays the requests and commits them.

## A mount that does not start

For all options of the mount, see [`slicefs mount`](commands.md#slicefs-mount).

### The mount point is in use

```text
mountpoint <mountpoint> is already in use:
  <line of the mount table>
Run `slicefs unmount <mountpoint>` or `umount <mountpoint>` first.
```

A file system is already mounted at `<mountpoint>`. The second line of the message is the line of the mount table for that file system. Unmount that file system first with one of the two commands of the message, or use another mount point.

### Another mount of the store runs on this machine

The first `slicefs mount` of a store on this machine becomes the store process of the store. A later `slicefs mount` of the same store sends a request to the store process. The store process then serves the new mount too. The later command stays in the foreground until its own mount ends. The store process ends after the last mount of the store ends. The messages below refuse a later mount.

```text
this mount gives other values for options of the whole store than the store process of <store> runs with:
<lines>
give the same values, or leave these options out, or unmount the other mounts of the store first
```

Each line of `<lines>` names one option:

```text
<option>: the store process has <value>, this mount has <value>
```

Each mount has its own root (`--branch`, `--root`, `--commit` or `--temp`), its own mount point, and its own values of `--read-only`, `--follow-interval`, `--tar`, `--force-takeover`, `--hash` and `--chunk-profile`. The options that set how the store process runs are options of the whole store. The first mount sets them. The check compares only the values that the later mount gives: as a flag, as a `SLICEFS_*` variable or as a key of the configuration file. An option that the later mount does not give takes the value of the store process. Give the same value, remove the option, or unmount the other mounts of the store first. For a store at a URL, `--local-dir` is also an option of the whole store.

```text
a mount of this store with no run folder (key run_dir) or by an older SliceFS runs on this machine (its control files are in <folder>); unmount that mount first, then mount again
```

SliceFS refuses a mount of a store at a URL. Another mount of the same store runs on this machine. That mount keeps the control files of the store in `--local-dir`. That mount is from an older release, or it has no run folder: no key `run_dir`, no `XDG_STATE_HOME` and no `HOME` (for example, in a service). Unmount that mount, then mount again. To prevent this problem, give each mount of the store the same run folder.

```text
Note: no run folder (no key run_dir, no XDG_STATE_HOME and no HOME): the control files of this store are in its folder in --local-dir, so a mount of this store with another --local-dir starts its own store process.
```

The mount runs. SliceFS found no run folder, so it keeps the control files of a store at a URL in `--local-dir`. To get one store process for the store with any `--local-dir`, set the key `run_dir` (see [config.md](config.md)).

```text
root <branch> is already mounted writable at <mountpoint> by the store process of this store; a root has one writable mount. Unmount it first, or mount a tag of it, or mount it with --read-only
```

A branch has one writable mount. The message names the mount point of that mount. Unmount that mount, mount a tag of the branch, or mount the branch with `--read-only`.

```text
the running store process of <store> is an older SliceFS release; it cannot add a mount. Unmount its mount, then mount again with this release
```

The store process runs an older release of SliceFS. That release cannot add a mount. Unmount its mount. Then mount again with this release.

```text
the store process of <store> is ending now; run the mount again when it has ended
```

The last mount of the store process ended, and the process stops now. Wait until the process stops. Then mount again.

```text
this mount of <store> does not add mounts
```

A program that embeds SliceFS mounts the store. Such a program does not add mounts. Stop its mount first. A `--read-only` mount does not get this message: it runs alone in its own process.

```text
<store>/ctl/mounted.lock is held by another process: another mount of this store runs on this machine
```

A program that embeds SliceFS starts a mount of the store while another mount of the store runs on this machine. Such a program does not join the store process. Unmount the other mount first. To find it, look for a `slicefs mount` process with this store.

### The branch is held by a live writer

```text
branch <branch> is held by a live writer; use --branch to mount another branch, or stop that mount
```

Another mount (on this machine or on another machine) writes the branch now. A branch has one writer at a time. Stop that mount, or mount another branch with `--branch`.

```text
branch <branch> is held by writer <writer>; waiting up to <time> for it to renew (waited <time>); if that process is dead, use --force-takeover
```

The writer of the branch did not renew its lease in time, and the mount waits for the renew. If you know that the process of the writer is dead, `--force-takeover` takes the branch at once. That writer loses the data that no commit has. See [Writer leases](refs-overview.md#writer-leases).

### The store has no header

```text
store not found at <store>: it has no header (the tag sys/format); make one with: slicefs store create
```

```text
<store> has data but no store header (the tag sys/format is missing). This SliceFS does not open a store with no header.
```

The path is not a store that `slicefs store create` made. Check the path. For a new store, run `slicefs store create <store>` one time.

### A command holds the store lock

```text
<store> is in use: a command that holds the store lock runs now. Run the command again when it ends.
```

A read-only mount of a store that this release can only read shares the store lock with other readers. Another SliceFS command holds the lock alone now. Wait until that command ends, then mount again.

### Linux: no FUSE

The mount needs the device `/dev/fuse`. As a normal user, the mount also needs the helper `fusermount3` (or `fusermount`). If no helper is found, the error contains:

```text
no FUSE mount helper found, tried <list> (set FUSERMOUNT_PATH to override)
```

Install the FUSE package of your Linux distribution. This package has `fusermount3`. If there is no device `/dev/fuse`, the kernel needs FUSE (the module `fuse`). In a container, give the container the device `/dev/fuse` and the capability `SYS_ADMIN` (see [Docker image](install.md#docker-image)).

## A busy unmount

For all options, see [`slicefs unmount`](commands.md#slicefs-unmount). The steps of the command are in [Unmount](README.md#unmount-slicefs-unmount): first a soft unmount, then it stops the processes that use the mount, then a force unmount.

```text
Failed to unmount <mountpoint>. Try: sudo umount -l <mountpoint>
```

```text
Failed to unmount <mountpoint>. Try: sudo diskutil unmount force <mountpoint>
```

No unmount step worked. The first message is from Linux, and the second message is from macOS. A program still uses the mount. Close the programs that have files open in the mount, and leave the directory in each terminal. To find the programs, run `lsof +D <mountpoint>`. Then run the unmount again, or run the command of the message.

```text
<mountpoint> is not mounted; no process was stopped.
```

The soft unmount failed, and the mount table does not have the path. Check the path: use the same path as at the mount.

```text
<mountpoint> is unmounted, but <store> is still in use 30 s later: the SliceFS daemon has not exited. Wait for the daemon, or end it.
```

```text
<mountpoint> is unmounted, but the SliceFS daemon (pid [<pid>]) still runs 30 s later. Wait for it, or end it.
```

The mount point is free, but the mount process did not stop in 30 s. Before the process stops, it makes its last commit. A large commit can take more time. You get the first message only when you gave `--store` to the unmount. You can get the second message with or without `--store`. Wait until the process stops. To end the process, you need its pid. The second message shows the pid. The mount also writes its pid into the file `ctl/mounted.lock` of the store. Without `--store`, the command finds the mount process only by the text of its command line. Thus the command does not find a mount whose mount point was written in another form (for example, as a relative path). With `--store`, the command also uses the pid in the lock of the store. This is more reliable.

With or without `--store`, `slicefs unmount <mountpoint>` waits only for the end of the mount at that mount point. This is also true for the first mount point of a store process. The store process continues to serve its other mounts. The store process stops after its last mount ends.

### A mount that did not unmount in time at a signal

```text
Signal <n>: <mountpoint> did not unmount in <secs> s. Its FUSE session stops now, and its final commit follows. Programs with open files in it get I/O errors.
```

The store process got SIGTERM, SIGINT or SIGHUP. A program had a file open in the mount point of the message. Thus the unmount did not work in the time limit. The key `mount.unmount_limit` sets this limit (the default is 5 s). After the limit, the process writes this line and removes the mount point. On Linux, it uses a lazy unmount. On macOS, it uses a forced unmount. Then the process stops the FUSE session of that mount. The mount gets its final commit and gives its lease back, and the process ends. The programs with open files in that mount got I/O errors. To prevent this, close the files before the signal (to find the programs, run `lsof +D <mountpoint>`), or set a larger `mount.unmount_limit`.

### A busy mount point at a signal

```text
Signal <n>: these mount points are busy: <mountpoints>. The other mounts unmount with a final commit. Close the open files in the busy mount points, or send the signal again to exit at once with no final commit for the mounts that still run.
```

A later `slicefs mount` (a mount that joined the store process) writes this line when it gets SIGTERM, SIGINT or SIGHUP and cannot unmount its mount point. A program uses that mount point. That mount continues to run in the store process. Close the files in the mount point, and leave the directory in each terminal. To find the programs, run `lsof +D <mountpoint>`. Then run `slicefs unmount <mountpoint>`. The mount ends with its final commit. You can also send the signal again. Then the command exits, and the store process ends that mount when it sees that the command is gone.

## Commands beside several mounts

These messages come while two or more roots of one store are mounted on this machine.

```text
several roots of <store> are mounted; give the ref: slicefs root commit <store> REF
```

`root commit` with no ref commits the mounted branch. When several roots are mounted, the command does not know which branch to commit. Give the ref.

When you mount a branch that has no commit, the mount makes the first commit of the branch at its start. Thus the branch is a ref from the start of its mount, and `root commit` can name it.

## FUSE-T problems (macOS)

On macOS, SliceFS needs FUSE-T 1.2 or later with its FSKit backend. See [Install SliceFS on macOS](install.md#macos).

```text
FUSE-T not found. Install from https://github.com/macos-fuse-t/fuse-t/releases
```

FUSE-T is not installed. Install it, for example with `brew install --cask macos-fuse-t/cask/fuse-t`.

```text
FUSE-T <version> is too old. Minimum required: 1.2.0 (for the FSKit backend). Please update FUSE-T from https://github.com/macos-fuse-t/fuse-t/releases
```

Update FUSE-T to 1.2.0 or later.

```text
FSKit backend not available. It requires macOS 26+ and fuse-t.app installed at /Applications/fuse-t.app; then enable FUSE-T in System Settings > General > Login Items & Extensions > File System Extensions.
```

FSKit needs macOS 26 or later, and the FUSE-T app must be in `/Applications`. Enable FUSE-T in System Settings > General > Login Items & Extensions > File System Extensions, then mount again.

```text
the nfs backend was removed; SliceFS uses fskit (the default and only backend)
```

The options `--backend nfs` and `--backend smb` are refused. Remove the option, or use `--backend fskit`.

## If the problem stays

If this page does not solve the problem, report a bug. The page [Report a bug](reporting-bugs.md) tells you how to run `slicefs report`, how to keep the messages of the mount, and what not to paste.
