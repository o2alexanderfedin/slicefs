# Branches, tags and pins

A ref is a name for one commit. This page is a manual of the `slicefs root` and `slicefs pin` commands and of the mount options that take a ref. The basic mount and unmount steps are in [README.md](README.md). How refs, leases, holds and journals fit together is in [refs-overview.md](refs-overview.md). How the store keeps refs is in [refs.md](../design/refs.md).

| Kind | Engine name | Who writes it | End time | Mount |
|---|---|---|---|---|
| branch | the name, or the text of the ID | one mount at a time (the writer lease) | none | writable |
| tag | the name, or the text of the ID | nobody (it is made once and does not change) | none | read-only |
| pin | `pin/<uuid>` | nobody | optional (`--ttl`) | read-only |
| temp branch | `tmp/<uuid>` | the mount that made it | 24 hours | writable, but only through `--commit HASH --temp` |

Every command in this page takes a store as its first argument. A store is a folder, or `s3://BUCKET/PREFIX` when the build has the `s3` feature.

## Names

- A name has these rules. It is not empty. It does not start with `-`. It has no control character. It has at most 255 UTF-8 bytes. A branch or tag name used as a backend key must also fit in 240 encoded bytes: lowercase ASCII letters, digits, underscores, hyphens and non-leading dots take one byte each; other UTF-8 bytes take three. For example, 240 lowercase letters, 80 uppercase letters or 40 copies of é fit. Named pins use an internal `pin/ID` key; their display name is stored in the ref note. It does not look like an ID (a UUID, with hyphens or as 32 hex digits). A refused name gives a message such as `the name pin/x is refused: the prefixes pin/, tmp/ and sys/ are reserved`.
- The prefixes `pin/`, `tmp/` and `sys/` are reserved. The store uses `sys/` for itself.
- A name that a ref has is taken. A deleted name is also taken, until a collector run frees it (see [Space and cleanup](#space-and-cleanup)). The message is `the name feature is taken: a ref has this name, or it was deleted and the collector has not freed the name yet`.
- A branch and a tag can have the same name. Then a command that takes a ref stops, and it lists the matches.
- `root commit --snapshot --name N` and `root clone --kind tag --name N` are successful when the tag `N` has the same tree. Then the command makes nothing, it prints the ID of that tag, and it writes `note: the tag N exists with the same tree; nothing was made` on stderr. A tag `N` of another tree gives the message of a taken name.
- `slicefs seed --name N` and `slicefs import --name N` make the tag `N`, with no parent. `--name` is necessary. When the tag `N` has the same tree, the command makes nothing. It prints the ID and the name of that tag, and it writes `note: tag N exists with the same tree; nothing was made` on stderr (exit code 0). A tag `N` of another tree gives `tag N is taken by another tree` (exit code 1), and the command writes nothing. See [README.md](README.md#run-the-same-seed-again).
- Only `slicefs root create` and `slicefs root clone` make a branch. `slicefs seed` and `slicefs import` make only tags.
- A mount writes the branch that is named after the host. There is no default branch. The global option `--branch NAME` names the branch that a command works on.

### The `<ref>` argument

A command that takes a `<ref>` looks for the ref in this order:

1. A full ID (with hyphens, or 32 hex digits).
2. A name. If two refs of the accepted kinds have the name, the command stops and lists them.
3. A prefix of an ID of at least 6 hex digits. Hyphens in the prefix are ignored. A prefix matches refs of all kinds. A name is tried before a prefix.

If more than one ref matches, the command stops and writes nothing. It prints the matches on stderr (the list shows at most 20):

```
slicefs root error: "x" is ambiguous; it matches:
  01a24d52-713a-71cb-a668-3d47c9ced8c0  branch  x
  01a24d52-72c0-7dcd-a4c9-a9f07520a684  tag  x
```

Other errors:

```
slicefs root error: no ref matches "nosuch"
slicefs root error: "abc12" is too short: an ID prefix needs at least 6 hex digits
```

A command that does not take a kind says so: `ref <id> "<name>" is a branch; this command does not take that kind`.

## Properties

The properties of a ref are written once, when the ref is made, in the note of its first commit (`Commit.note`). The note holds the ID, the kind, the name, the creation time, the end time, the parent ref, and free properties. A free property has a key of at most 64 bytes and a value of at most 1024 bytes. No command sets a free property now: `root create` and `root clone` take only `--name`.

`root set` and `root unset` are refused with this message:

```
slicefs root error: not supported on this store: properties are written once, when the ref is made
```

## `slicefs root create <store> [--name N]`

Makes a branch with an empty root directory and no parent. It prints the ID of the branch. With `--json`, it prints `{"id": ..., "target": ...}`. The branch is there when the command returns. The command works beside a mount.

```
$ slicefs root create <store> --name feature
01a24d45-e3f2-7998-923c-73d1e05ed811
```

## `slicefs root list <store> [--kind KIND]`

Lists the refs of a store, in the order of their IDs. `--kind branch|tag|pin|temp` shows one kind. The command takes no lock and does not ask a mount. It reads the names in the store.

```
$ slicefs root list <store>
ID          KIND    NAME     TARGET        PARENT        CREATED               EXPIRES               WRITER  FLAGS  MOUNT  PROPS
01a24d45b   branch  host-a   539d79a625d0  -             2026-12-06T21:32:22Z  -                     -       -      -      -
01a24d45e3  branch  feature  f27e3979751b  -             2026-12-06T21:32:35Z  -                     -       -      -      -
01a24d45e5  tag     base     539d79a625d0  01a24d45b21d  2026-12-06T21:32:36Z  -                     -       -      -      -
01a24d45e6  tag     v1       539d79a625d0  01a24d45b21d  2026-12-06T21:32:36Z  -                     -       -      -      -
01a24d45e8  pin     keepme   539d79a625d0  01a24d45b21d  2026-12-06T21:32:36Z  2026-12-13T21:32:36Z  -       -      -      -
```

| Column | Value |
|---|---|
| `ID` | The shortest prefix of the ID that no other ref has and that is not the name of a ref. It has at least 6 hex digits. |
| `KIND` | `branch`, `tag`, `pin` or `temp`. |
| `NAME` | The name, or `-`. |
| `TARGET` | 12 hex digits of the commit hash (the digits 3 to 14: the first 2 digits are the tag of the hash). |
| `PARENT` | The first 12 hex digits of the ID of the parent ref, or `-`. |
| `CREATED` | The creation time, in UTC. |
| `EXPIRES` | The end time, in UTC, or `-`. |
| `WRITER` | The first 12 hex digits of the ID of the writer that has the lease of the branch, or `-`. |
| `FLAGS` | `mounted` when a writer has the lease. This writer can also be on a different machine. `damaged` when the note of the ref cannot be read. |
| `MOUNT` | The mount points of the ref on this machine, joined by `, `, or `-`. The column shows each mount of this machine that holds its lock in `ctl/`. This includes a mount of a tag or a pin, and a `--read-only` mount. For a store at a URL, the column also shows the mounts of this machine that use a different `--local-dir`. |
| `PROPS` | The free properties, as `key=value`. |

A control character in a name or a property is shown as an escape. `root list` shows the lease record. A writer that died shows as the writer and as `mounted`. This stays until an open of the branch, a command or the collector ends its lease (see [refs-overview.md](refs-overview.md#dead-leases-and-the-commands)).

With `--json` (`slicefs --json root list <store>`), the command prints one object with `schema` (the value is 2) and a list `refs`. A row has `id`, `id_short`, `kind`, `name`, `engine_name`, `target` (the whole commit hash), `parent`, `created_at`, `expires_at`, `mounted`, `mounts`, `writer` (the whole ID or `null`), `damaged` and `props`. `mounts` is a list of the mounts of the ref on this machine. Each mount has `mountpoint` and `access` (`read-write` or `read-only`). If the ref has no mount on this machine, the list is empty.

## `slicefs root clone <store> <source> [--name N] [--kind branch|tag]`

Makes a new ref at the last commit of `<source>`. The default kind is `branch`. The new ref has `<source>` as its parent. No object is copied: the store keeps the packs of that commit for the new name. The source can be a ref of any kind. It prints the ID. With `--json`, it prints `{"id": ..., "target": ...}`.

- No property of the source is copied. Only `--name` is set.
- A clone of a mounted branch takes the last commit of the branch. It does not take a change that the mount did not commit. The command runs beside the mount.
- A clone of a tag or a pin makes a branch that you can mount and write.
- A clone of kind `tag` gets a snapshot object (one object with the metadata of the commit). A snapshot of at most 64 MiB (the default whole-copy threshold) is copied in one GET; larger snapshots use ranged reads of the tail/roots and needed pages. Header, ref and other object reads are separate. With `--json`, a clone that found a tag of the same name and tree prints `"existed": true`.

## `slicefs root commit <store> [<ref>] [-m MSG] [--snapshot [--name N]]`

Commits the state of a branch or a temp branch now, and prints the commit hash. Without `<ref>`, the ref is the branch of this host (`--branch` names another). A tag or a pin is refused:

```
slicefs root error: ref 01a24d45-e544-7860-9466-ef109464a0fb is a tag: a tag or a pin names a fixed commit and takes no commit; commit a branch or a temporary branch
```

- On a mounted store, the mount runs the command. It commits the mounted branch, or prints the last commit of another ref. If the mount lost its lease, it refuses with `the lease of the branch of this mount is lost: another writer took it; a lost mount changes no ref; unmount it`.
- On a store that no mount holds, the command first replays a journal that a crash left on the branch of this host. Then it commits it. It prints the `Replayed` line on stderr. If the branch of this host is not in the store, the command stops and says `give the ref`.
- With no change, it prints the hash that the ref has and writes nothing. If you gave `-m`, it prints this note on stderr: `note: ref <id> has no change since commit <hash>; the message is not stored`.
- `-m MSG` (or `--message MSG`) sets the commit message. It has at most 65536 bytes. An empty message is no message.
- `--snapshot` also makes a tag at the commit that the command prints, also when there was no change. It prints the ID of the tag on a second line. `--name N` names the tag.

With `--json`, the output is `{"ref": ..., "commit": ..., "new": ..., "tag": ...}`. `new` is true when the command wrote a commit object. `tag` is `null` without `--snapshot`.

## `slicefs root keep <store> <ref> [--name N]`

Keeps a temp branch as a branch. It makes the branch `N` (or a branch with a new ID) at the last commit of the temp branch, with no end time. Then it deletes the temp branch. It prints the ID of the new branch. With `--json`, it prints `{"id": ..., "target": ...}`.

- `<ref>` must be a temp branch. A branch, a tag or a pin is refused.
- A temp branch that a live writer has is refused: `... is held by a writer (a mount): unmount it first`. A refused `root keep` makes no branch.
- If a crash left requests in the journal of the temp branch on this machine, the command first replays them onto the temp branch and commits them. It prints the `Replayed` line on stderr. Thus the new branch has each write that the mount acknowledged. If the journal does not replay, the command stops and makes nothing: `the write log of <name> did not replay, so nothing was kept: ...`.
- The new branch has a new ID, also without `--name`. Its parent ref is the temp branch.

## `slicefs root delete <store> <ref> [--force]`

Deletes a ref and prints its last commit.

```
$ slicefs root delete <store> host-a
deleted 01a24d45-b21d-7469-9967-5d23cae0e607 (host-a); last commit 1e539d79a625d0318b1f64a37677c7befe0d1a66942fb02ef4dbcd76b6e82c7df4
```

- A branch that a live writer has is refused, also with `--force`. A lease of a dead writer on this machine is ended first (see [refs-overview.md](refs-overview.md#dead-leases-and-the-commands)).
- The last branch of a store needs `--force`: `ref <id> is the last branch of the store; delete it with --force`.
- The engine leaves a tombstone. The name stays taken until a collector run frees it. A later collector round frees the data of the ref, if no other ref or lease reaches it (see [Space and cleanup](#space-and-cleanup)).
- With `--json`, the output is `{"deleted": ..., "last_commit": ...}`.

## `slicefs root log <store> <ref>`

Prints the history of a ref: the first-parent chain, newest first. One line for each commit: the short hash, the time (UTC), the first 8 hex digits of the node, and the message (`-` for no message).

```
$ slicefs root log <store> host-a
539d79a625d0  2026-12-06T21:32:23Z  3f1b866b  -
```

The chain ends at the first parent that the collector freed (a parent is a weak link). The last line is then `older commits were removed by the collector`, and the command works. A parent whose objects are in the store but do not read is an error. With `--json`, the command prints `schema`, `ref`, a list `commits` (`commit`, `time`, `node`, `message`) and `gone`. `gone` is the hash of the first commit that is gone, or `null`. The command takes no lock.

## `slicefs root tar <store> <ref> [-o FILE]`

Writes a tar archive of the commit of a ref.

- When the commit has a tar view (from `slicefs seed --tar-view` or `slicefs import --tar-view`), the command writes the stored bytes of the view. For a view of `slicefs import`, these are the bytes of the archive that was imported.
- Else it makes the canonical tar of the tree of the commit (POSIX ustar, entries in byte order of names). For the same tree, this gives the same bytes as a view of `seed --tar-view`.
- `-o FILE` (or `--output FILE`) writes to `FILE`. The command makes the file at the first byte, so a wrong `<ref>` does not change a file that is there. On an error, the command removes the file. The default, and `-o -`, is stdout.
- The command holds the commit while it reads, so a collector keeps it, also when the ref is deleted. It takes no lock, so it also runs while the store is mounted.
- For a branch, it writes the last commit. It does not write changes of a mount that are not committed.

The rules of the canonical tar are in [tar-view.md](../design/tar-view.md).

## `slicefs pin add <store> <commit> [--name N] [--ttl TTL]`

## `slicefs pin add <store> --ref <ref> [--name N] [--ttl TTL]`

Makes a pin at a commit and prints the ID of the pin. A pin keeps its commit and all that it holds. The commit is a full hash (66 hex digits; never a prefix), or the last commit of `--ref`.

- With a hash and no `--ref`, the command takes the first ref whose history has the commit. If no ref has it, it stops: `no branch, tag or pin has the commit <hash> in its history; give the ref with --ref`.
- The command checks the commit first. A commit that is not whole is refused, and nothing is made.
- `--ttl TTL` sets the end time: a number and one unit of `s`, `m`, `h`, `d` or `w` (for example `30m`, `24h` or `7d`). The most is 3650 days. The store keeps the end time, not the duration. A pin with no `--ttl` has no end time.
- A bad hash gives `abc is not a commit hash: a commit hash is 66 hex digits; ...`. A bad TTL gives `the TTL 5 is refused: a TTL needs a unit after the number: s, m, h, d or w, for example 24h`.
- With `--json`, the output is `{"id": ..., "target": ..., "expires_at": ...}`.

## `slicefs pin list <store>`

Lists the pins, with the columns of `root list`, also `MOUNT`. With `--json`, the output is the same as the output of `root list`.

## `slicefs pin rm <store> <pin>`

Deletes a pin and prints its commit. Only a pin is taken: use `root delete` for another kind. The name stays taken until a collector run frees it.

```
$ slicefs pin rm <store> keepme
removed pin 01a24d45-e82d-7df4-b812-8bdbc3d522f9; commit 1e539d79a625d0318b1f64a37677c7befe0d1a66942fb02ef4dbcd76b6e82c7df4
```

With `--json`, the output is `{"removed": ..., "commit": ...}`.

## A root on top of a branch

Can you make a root (a new ref) on top of a branch? Yes, in three ways. This table says what each way does.

| Way | Command | Kind that it makes | Commit that it takes | What it needs | What it refuses |
|---|---|---|---|---|---|
| Clone | `slicefs root clone <store> <ref> --name N [--kind branch\|tag]` | a branch or a tag | the last commit of `<ref>` (any kind of ref; also a mounted branch) | no mount, no hash, no lease | a name that is taken, a bad name, a ref that the selector does not find |
| Snapshot | `slicefs root commit <store> [<ref>] --snapshot --name N` | a tag | the commit that the command makes (or the head, if nothing changed) | a branch or a temp branch; works also while it is mounted | a tag or a pin as `<ref>` |
| Temp branch, then keep | `slicefs mount --commit HASH --temp --store <store> <mountpoint>`, then `slicefs root keep <store> <temp> --name N` | a branch | the last commit of the temp branch; the temp branch starts at `HASH` | a full hash of a commit that a ref has in its history; a temp branch that no live writer has | a temp branch that a mount holds |

Notes on the third way:

- It is the only way that can start at an old commit. A clone and a snapshot take only the last commit of a ref.
- A clean unmount deletes the temp branch. So `root keep` works only for a temp branch that the mount left. The mount leaves it when the final commit failed, or when the mount did not end cleanly.
- A temp branch of a mount that was killed stays held until the engine can prove that the writer is dead. On the same machine, in the same boot, the proof is at once. After a restart of the machine, `root keep` waits one `renew` and one `poll` if the machine has an id. A lease of another machine, or a lease with no proof, stays until the collector ends it, after `expire` (15 minutes). Until then `root keep` is refused. See [refs-overview.md](refs-overview.md#takeover-of-your-own-branch-after-a-crash).
- The temp branch ends 24 hours after its start. The expiry pass then deletes it.
- To keep the writes of a temp mount while it runs, use `slicefs root commit <store> <temp> --snapshot --name N` (a tag), or `slicefs root clone <store> <temp> --name N` (a branch). The tag or the branch keeps the data when the unmount deletes the temp branch.

## Mount a ref

`slicefs mount <mountpoint> --store <store> --root <ref>` mounts one ref.

| Kind of the ref | The mount |
|---|---|
| branch | writable, the same as `--branch <name>` |
| tag or pin | read-only: a write gives "Read-only file system". The mount holds the commit, so the collector keeps it, also when the tag is deleted. |
| temp branch | refused: keep it first with `slicefs root keep` |

- `--root` with a branch and another `--branch` is refused: `--root names the branch <a> and --branch names <b>; give one of them`.
- `--root` of a ref that does not exist is refused: `cannot mount <selector>: no ref matches "<selector>"`.
- A store that this release can only read refuses `--root` and `--commit --temp`.
- Without `--root`, the mount writes the branch of this host. If the branch is not there, the mount makes it. If the branch has no commit, the mount makes its first commit at the start, with an empty root directory. Thus `root list` and `root commit` see the branch from the start. If the mount fails after this first commit, the branch keeps this one commit.
- A mount of a tag, a pin or a temp branch prints one line at its start: `Ref: <id> (<name>), tag, read-only.` or `Ref: <id> (-), temp, writable.` (`<name>` is `-` for a ref with no name).
- A mount of a tag or a pin tells the kernel to keep these items with no expiry (a time to live of 365 days): the attributes, the names, the directory listings and the file data. The commit of a tag never changes. A second read of a file, a `stat` or an `ls` then sends no request to the mount. A test checked this on Linux FUSE. It was not tested on macOS with FUSE-T. The mount takes no store lock, and it writes only its hold lease. As the first mount of the store on this machine, it still takes `ctl/mounted.lock` of this machine.
- A thread of the mount renews the hold of a tag or a pin. If the hold is lost, the mount prints `the hold on <name> is lost: reads of data that the collector freed fail with an error; unmount this mount`.
- The first mount of a store on this machine becomes the store process of the store. It holds the lock `ctl/mounted.lock`. A later mount of the same store joins the store process: another branch, a tag, a pin or a `--read-only` mount. The store process serves that mount too, and the later `slicefs mount` stays in the foreground until its own mount ends. Each mount holds its own lock file `ctl/mount-<id>.lock`. A branch has one writable mount. A second writable mount of the same branch is refused, and the message names the mount point of the first mount. For an S3 store, the folder `ctl` is in the run folder of the user (the key `run_dir` in [config.md](config.md)). This folder is the same for each `--local-dir`. The locks are local to one machine. The lease of the branch stops a second writer of the same branch on another machine.

### The tar view as a file: `--tar`

```
slicefs mount <mountpoint> --store <store> --root <tag> --tar
```

This shows the stored tar view of a tag or a pin as one read-only file.

- The file is `<name>.tar`, where `<name>` is the name of the tag or the pin. The file is `<id>.tar`, with the ID of the ref, in these cases: the ref has no name, the name has a `/`, or the name with `.tar` is longer than 255 bytes.
- The bytes are the same as the output of `slicefs root tar`. A read reads only the chunks that it needs, and the kernel keeps what it read.
- The file has mode 0444. A write gives "Read-only file system".
- At the start, the mount prints `Tar view: <name>.tar (<n> bytes), read-only.`
- A commit with no stored view is refused: `<ref> has no stored tar view; make one with slicefs seed --tar-view or slicefs import --tar-view`.
- A branch is refused: `--tar mounts a tag or a pin (a fixed commit); <ref> is a branch`.
- `--tar` cannot go with `--commit`, `--temp`, `--read-only`, `--follow-interval` or `--force-takeover`.

### A temp branch: `--commit HASH --temp`

```
slicefs mount --commit <hash> --temp --store <store> <mountpoint>
```

This mounts the commit `<hash>` writable. It does not move a branch. It makes the temp branch `tmp/<uuid>`, with the commit as its first commit, and mounts that branch.

- `<hash>` is a full commit hash of 66 hex digits. `slicefs root log <store> <ref> --json` shows full hashes.
- The mount takes the first branch, tag or pin (in the order of the IDs) whose history has the commit. It makes the new branch from it. No object is copied. That ref is the parent of the new branch. If the commit is not the head of that ref, the mount checks it whole first, so a large state takes more time.
- The new branch has no name. Its end time is 24 hours after the start.
- The writes and the commits of the mount move only the new branch.
- `--commit` needs `--temp`, and `--temp` needs `--commit`. `--commit` cannot go with `--root`.

A clean unmount deletes the temp branch. A clean unmount is `slicefs unmount <mountpoint>`, or a SIGTERM, SIGINT or SIGHUP to the mount process. The mount makes its last commit, gives the lease back, and deletes the branch. Then it prints one line on stdout:

```
temp branch <id> removed; final commit <hash>
```

With `--json`, the line is `{"final_commit": ..., "removed": true, "temp_branch": ...}`.

No ref names the final commit after the unmount, so the collector can free it. If the mount does not end cleanly, the branch stays. The mount prints a note on stderr that gives the end time and the command that keeps the branch.

### A branch that another machine writes: `--read-only`

```
slicefs mount <mountpoint> --store <store> --read-only [--branch NAME] [--follow-interval SECS]
```

The mount shows a branch read-only, through a reader that holds its newest commit. It takes no writer lease and writes no data. It writes only the hold records of its reader, so that a collector keeps the commit that it reads. The writer of the branch (for example on another machine) continues.

- `--follow-interval SECS` is the time between two looks at the head of the branch. The default is 10. One look reads one small record. The value 0 shows only the commit that the mount opened.
- A new commit shows for new opens and new lookups, within the interval and the attribute time of one second.
- A file or a folder that is open keeps its commit. A reader never sees a file change under an open handle.
- The mount keeps at most 4 commits open at a time. When open handles use older commits and the limit is reached, the mount keeps the commit that it shows. It prints a note, and it shows the new commit after some of the old handles close.
- A read-only mount joins the store process of the store when one runs on this machine. With no store process, the mount runs alone in its own process and does not take `ctl/mounted.lock`. Thus a writable mount of the same store can start later on the same machine.
- The mount refuses a branch that has no commit, `--follow-interval` without `--read-only`, and `--read-only` together with `--root`, `--commit`, `--temp` or `--force-takeover`.
- If the branch is deleted, the mount keeps its last commit and prints `branch <name> has no commit now; the mount keeps the last commit that it has`.

### `--force-takeover`

`--force-takeover` takes the branch at once from the writer that has its lease. The old writer loses the data that no commit has. See [refs-overview.md](refs-overview.md#writer-leases).

## Expiry

A pin and a temp branch can have an end time. The expiry pass deletes a pin or a temp branch whose end time is over. A branch and a tag of a user have no end time, and the pass never deletes them.

- The pass runs at the start of each command that changes refs (`root create`, `root clone`, `root commit`, `root keep`, `root delete`, `pin add`, `pin rm`). It also runs at the start of a writable mount, and in `slicefs gc`.
- The pass deletes each ref by name. The engine leaves a tombstone.
- A temp branch that a live writer has stays. The pass prints `note: expired ref <id> (<name>) stays: it is mounted`. A lease that the engine proves dead is ended first, so the pass deletes that temp branch.
- The pass prints `note: removed expired ref <id> (<name>)` for each ref that it deletes.
- If the clock is behind the newest creation time of the refs in the store, the pass deletes nothing. It prints `note: expiry skipped: the clock (<time>) is behind the newest ref of this store (<time>); ended refs stay until the clock passes it`.
- A ref whose note does not read never ends. The pass prints a note.

## Commands beside a mount

`root create`, `root list`, `root clone`, `root keep`, `root delete`, `root log`, `pin add`, `pin list` and `pin rm` do not need the mount. Each makes or reads names in the store, and a second machine sees the change at once. Only `root commit` goes through the mount, because the mount has the writer of its branch.

## Space and cleanup

A command that deletes a ref (`root delete`, `pin rm`, the expiry pass) frees no object. The engine collector frees the objects that no ref and no lease reaches.

Run the collector with `slicefs gc <store> [--grace SECS] [--name-grace SECS] [--for SECS]`. The command does these steps:

1. It runs the expiry pass.
2. It ends the lease of each branch whose writer is dead on this machine. Only the proof of the same boot counts. A lease of an earlier boot stays, also when the machine id is the same. The collector ends that lease after `expire` (15 minutes).
3. It runs rounds of the collector until one round does nothing, at most 16 rounds. With `--for`, it then runs rounds for that number of seconds more.
4. It prints one line about the store index.
5. It prints the size of all packs before and after.

A round frees the packs that no ref and no lease reaches. It also copies the live part of a pack that is one fifth dead to a new pack, and puts small packs together.

The output looks like this:

```
expiry: no ended ref
gc: freed 1 packs, 540 bytes; copied 0 bytes; expired 0; names freed 3; damaged 0; missing 0; skipped 0
gc: freed 0 packs, 0 bytes; copied 0 bytes; expired 0; names freed 0; damaged 0; missing 0; skipped 0
store index: built 1 shards, merged 0 deltas, deleted 0 old index objects
store disk usage: before 203556 bytes (3 packs), after 203016 bytes (2 packs)
```

The first line is `expiry: removed <n> ended ref(s)` when the expiry pass deletes refs. Each round prints one `gc:` line:

| Field | What it is |
|---|---|
| `freed` | The packs and bytes that the round deleted. |
| `copied` | The bytes of live data that the round copied to new packs. |
| `expired` | The dead writers and readers that the round ended. |
| `names freed` | The deleted names that can be used again. |
| `damaged` | The packs that do not read. |
| `missing` | The live objects that no pack has. |
| `skipped` | 1 when a name was made or changed while the round read the names. The round then deleted no pack. The next round tries again. |

The store index is a list of each object and the pack that has it. With an index, a branch open does not read the table of each pack. Only the collector builds the index. The first collector round on a store with no index builds it. A round runs in `slicefs gc`, and in a writable mount with `--gc-interval`. A delta is a small index object for new packs. A later round merges the deltas into a new index.

A round builds a new index in these cases:

- The store has no index that reads.
- The round deleted packs.
- The deltas hold one eighth or more of the bytes of the index.
- There are 64 deltas or more.
- A pack has objects that the index and the deltas do not name. A writer that writes no delta makes such packs. An example is a v2.6.0 or v2.7.0 binary. Until the new build, each branch open that needs these objects reads the table of each pack.

After all rounds, the command prints one `store index:` line:

| Line | What it means |
|---|---|
| `store index: built <n> shards, merged <m> deltas, deleted <k> old index objects` | A round wrote a new index in `<n>` parts (shards). It merged `<m>` deltas. Then it deleted the `<k>` objects of the deltas and of the older index. |
| `store index: no build, the index is up to date` | The store has an index, and there is no delta. The index names a place of each object in each pack. |
| `store index: no build, <m> new deltas are below the rebuild limit` | The store has an index. The `<m>` deltas are too few or too small for a new build. |
| `store index: no build, a newer SliceFS version wrote the index` | This version does not know the form of the index. It does not change or delete it. |
| `store index: no build, no build number is free` | An index key has the last build number. No new index can get a number. |
| `store index: no build, the index build is off` | The collector does not build the index. |
| `store index: no build, no round of the collector ran` | No round got to the index step. For example, another collector ran. |
| `store index: no build` | The index step of the round failed before it decided if a build was necessary. See the end of the line. |

A round with no build can delete an older index that an earlier round did not delete. Then the line ends with `; deleted <k> old index objects`. When an index object does not read, the line ends with `; <d> damaged index objects kept`. These objects stay in the store.

When the index step of a round fails (for example, a write of an index object or of a local scratch file fails), the line ends with `; the index step failed in <n> rounds, the next round tries again`. The index only helps to find objects. Thus the round still deletes the packs that it chose. When the index step fails in one or more rounds of the run, `slicefs gc` exits with status 3. This is also true when a different round built the index or found that it is up to date. The reason: a later round can delete packs after its index build fails. Then the index can name packs that are not in the store. See [Exit status of `slicefs gc`](#exit-status-of-slicefs-gc).

- `--grace SECS` is the time between the choice of a pack and its delete. The default is 0.
- `--name-grace SECS` is the time that a deleted name stays taken, on the clock of the process. The default is 24 hours. A new process starts the count again. So a run of `slicefs gc` frees a name only in one of two cases. The process runs for that time (use `--for SECS`). Or you give a smaller value. Existing writers must also have ended. If the backend cannot safely delete a version conditionally, the tombstone stays even after the grace period.
- The command takes no lock. It is safe beside mounts of this machine and of other machines. If another collector runs, the round prints `gc: another collector runs; this round is skipped`. That is not an error.
- Two readers of this machine stop the command: a mount of a store that this release can only read (see [upgrade.md](upgrade.md)), and a `slicefs rehash` that copies the store. The message is `<store> is in use: a read-only mount or a rehash reads it. Wait until it ends, then run gc again.`

A writable mount can run the collector in a thread: `slicefs mount --gc-interval SECS` runs one round every SECS seconds. The default is 0 (off). A mount of a tag, a pin or a branch that is read-only does not run it.

A pin keeps its commit through every collector run, also when the branch that made the commit has new commits.

### Exit status of `slicefs gc`

| Code | What it means |
|---|---|
| 0 | gc worked, and the index step did not fail in a round. |
| 1 | The command was refused or failed. The code is also 1 when a pack does not read or a live object has no pack. Then the message is `gc: <n> packs do not read and <m> live objects have no pack: run slicefs scrub`, and you must run `slicefs scrub`. When the index step also failed, the code is 1, not 3. |
| 2 | The command line is wrong. |
| 3 | The store-index step failed in one or more rounds. gc still deleted the packs that it chose. The report on stdout says what gc freed. The next gc tries the index step again. The message is `gc: the store-index step failed; the report on stdout says what gc freed, and the next gc tries the index step again`. When the store-index step fails and the store is also busy, the code is 3, not 75. If a later round gave up on the busy store, the report on stdout has the line of that round. |
| 75 | The store is busy: a round of gc gave up, because no pack upload of the store ended for the stall limit (`mount.stall_limit`). Nothing is lost. Run gc again later. The message is `gc: all upload slots stayed busy for <n> ms`. |

With `--json`, the message is one JSON object `{"error": "..."}` on stderr.

The collector of a mount (`--gc-interval`) does not stop when its index step fails. Its next round tries the index step again.

## After a crash

A crash of a mount leaves a journal on this machine. The next mount of that branch replays it and commits it. `slicefs root commit <store>` also replays it, with no mount. A temp branch that a crash left stays until its end time. `root keep` and `root delete` take it when the engine can prove that the writer is dead (see [A root on top of a branch](#a-root-on-top-of-a-branch)).

## Exit status

| Code | What it means |
|---|---|
| 0 | The command worked. |
| 1 | The command was refused or failed. The message on stderr says why. |
| 2 | The command line is wrong: an unknown option, a missing argument or a bad value of `--kind`. |
| 3 | Only `slicefs gc` uses this code. The store-index step failed. See [Exit status of `slicefs gc`](#exit-status-of-slicefs-gc). |
| 75 | The store is busy: no pack upload of the store ended for the stall limit (`mount.stall_limit`). Nothing is lost. Run the same command again later. `slicefs gc`, `slicefs root commit` and `slicefs root keep` can end with this code. |

A closed stdout is not an error. If the reader of stdout stops, for example in `slicefs root list <store> | head -1`, the command ends its output and exits with code 0.
