> **Changed in phase 41.** Refs are engine names now. `root set`, `root unset` and a change of the default branch are refused (`not supported on this store: properties are written once, when the ref is made`). There is no default branch: a command without a ref takes the branch of this host (`--branch` names another). `root list`, `root create`, `root clone`, `root delete`, `pin add` and `pin rm` run beside a mount; only `root commit` goes through it. The sections on `mount --root`, temporary branches and `root keep` describe the engine model. The sections below them that still talk about the registry, the write log switch, the default branch or `root set` describe the old model and are not rewritten yet.

# Branches, tags and pins

A SliceFS store keeps a registry of refs. A ref names one commit. GC keeps the
objects of every ref target, so a ref keeps a state of the store alive.

## What a ref is

A ref has these parts:

- An ID (a UUIDv7). The commands show the shortest prefix of it that is unique
  in the store, with at least 6 hex digits. A command reads a name before an
  ID prefix (see the section on the `<ref>` argument). So when a prefix is
  equal to the name of a ref, the commands show a longer prefix. The prefix
  that a command shows always selects the ref of its line.
- A kind: `branch`, `tag`, `pin` or `temp` (a temporary branch).
- A target commit, a creation time and an optional parent commit.
- Properties. The usual one is `name`. A ref does not need a name.

A store can have a default branch. `slicefs seed` makes the first branch of a
store, names it `main` and makes it the default branch.

This page describes the `root` commands and the `pin` commands. A command that
changes the store, a mount start and an offline `slicefs gc` also remove the
refs that have reached their end time (see the section on expiry).

## Mount a ref: `slicefs mount --root <ref>`

`slicefs mount <mountpoint> --store <store> --root <ref>` mounts one ref of
the store. `<ref>` is a full ID, a name or an ID prefix (see the section on the
`<ref>` argument). To mount a branch read-only, see the section "A read-only mount of a branch: `--read-only`".

| Kind of the ref | The mount |
|---|---|
| branch | writable, the same as `--branch <name>` |
| tag or pin | read-only, through a reader that holds the commit |
| temporary branch | refused: keep it first with `slicefs root keep` |

`--root` of a branch with another `--branch` is refused
(`--root names the branch <a> and --branch names <b>; give one of them`). A name
or an ID that no ref has is refused with `cannot mount <selector>: no ref
matches "<selector>"`. A refused mount writes nothing. A store that this
release can only read (an unknown `ro_compat` flag) refuses `--root` and `--commit
--temp`: `a mount of a ref (--root) or of a temporary branch (--commit --temp)
needs a store that this release can write`.

Without `--root`, the mount writes the branch of this host (`--branch` names
another). There is no default branch.

At the start, a mount of a tag, a pin or a temporary branch prints one line:

```
Ref: <id> (<name>), tag, read-only.
Ref: <id> (-), temp, writable.
```

`<name>` is `-` when the ref has no name. A pin has `pin` in the place of
`tag`. On one machine, a store has one mount at a time. This is also true for
two different refs. A second mount of the same store on the same machine is
refused with this message:

```
<store>/ctl/mounted.lock is held by another process: another mount of this store runs on this machine
```

On another machine, a second mount of the same branch is refused by the lease of
the branch. The error text is the busy text of the lease. `slicefs root list`
shows the writer of each branch.

### A tag or a pin mount

A tag or a pin names a commit that must not change, so its mount is read-only:

- The mount shows the tree of the commit that the ref names, not the tree of
  a branch.
- The mount has the `RO` option, and each request that changes the store gets
  `EROFS` from the daemon. There is no writer, no write log and no commit, and
  no flusher or commit timer starts.
- The mount holds a reader of the commit. The reader keeps a hold on the
  commit: the collector keeps its objects while the mount runs, also when the
  tag or the pin is deleted or expires. A thread renews the hold at the same
  interval as the lease of a branch. If the hold is lost, the mount prints
  `the hold on <name> is lost` and a read of data that the collector freed
  fails with an error.
- The mount takes no lease of a branch. The branch of this host stays free for
  another machine, and a write log that a crash left on it stays as it is: the
  next mount of that branch replays it.
- The mount holds the lock file `ctl/mounted.lock` of this machine until it
  ends. It holds no lock on the store folder.

To change the state that a tag names, make a branch at it with `slicefs root
clone <store> <tag> --name <name>`, and mount the branch.

### A read-only mount of a branch: `--read-only`

Use `slicefs mount <mountpoint> --store <store> --read-only [--branch <name>] [--follow-interval <secs>]` to mount a branch read-only. Use it to read the branch of another machine while that machine writes to it.

- The mount does not take the lease of the branch. It does not write a write log and does not make a commit. The writer of the branch continues to run.
- The mount holds a reader of the newest commit of the branch. The collector keeps the objects of that commit while the mount runs. A thread renews the hold.
- The mount does not take the lock file `ctl/mounted.lock`. A writable mount of the same store can run on the same machine.
- Every `--follow-interval` seconds (default 10), the mount reads the head of the branch. One read is one small record. When the branch has a new commit, new lookups, new directory listings and new opens show it. A new commit shows within the interval plus one second (the attribute time of the kernel). The value `0` turns the follow off. The mount then shows the commit that it opened.
- A file that is open keeps its commit. It reads the commit that it was opened on, so a reader never sees a file change under an open handle. An open directory keeps its commit in the same way. The mount keeps one reader for each commit that an open handle uses. The hold of a commit ends when the mount has moved on and the last handle of that commit is closed.
- The mount opens a file of a following mount with direct I/O. The kernel keeps no pages of the file, because the pages belong to the inode and not to the handle.
- If the hold of a commit is lost, the mount prints `the hold on <branch> is lost`. A read of data that the collector freed then fails with an I/O error. It does not fail with a damaged-data error.
- If the branch is deleted, the mount keeps the last commit and prints one note.
- The mount refuses a branch that has no commit. The message is `the branch <name> of <store> has no commit; a read-only mount shows a commit, so the writer must make one first`.
- The mount refuses `--follow-interval` without `--read-only`. It also refuses it for a store that this release can only read. For such a store, use `--follow-interval 0` or do not use the option.
- The mount refuses `--read-only` together with `--root`, `--commit`, `--temp` or `--force-takeover`.

## Temporary branches

```
slicefs mount <mountpoint> --store <store> --commit <hash> --temp
```

This command mounts the commit `<hash>` writable. It does not move a branch: it
makes the engine branch `tmp/<uuid>` (a ref of kind `temp`) with the commit as
its first commit, and mounts that branch.

- `<hash>` is a full commit hash: 66 hex digits. A prefix or a ref name is not
  accepted. `slicefs root log <store> <ref> --json` shows full hashes.
- The mount finds the first branch, tag or pin (in the order of the IDs) whose
  history has the commit, and makes the new branch from it by a fork: no object
  is copied. That ref is the parent of the new branch. A commit that is not
  the head of that ref is checked whole first, so a large state takes more time.
- The new branch has no name and the end time `expires`: 24 hours after the
  start. A live mount holds the lease of the branch, so the expiry pass never
  removes a mounted branch.
- The writes and the commits of the mount move only the new branch. The commit
  `<hash>` and all branches do not change.

`--commit` needs `--temp`, and `--temp` needs `--commit`. `--commit` cannot go
with `--root`. The command line refuses these mixes before the mount starts.
A refused temp mount makes no branch:

| Case | Message |
|---|---|
| The hash is not 66 hex digits | `<text> is not a commit hash: a commit hash is 66 hex digits; slicefs root log --json shows full hashes` |
| No ref has the commit in its history (also an object that is not a commit) | `cannot mount the commit <hash>: no branch, tag or pin has it in its history (...)` |
| The commit is not whole | `cannot mount the commit <hash>: ... is not whole in the store: <reason>` |

### At the unmount

A clean unmount deletes the temporary branch. A clean unmount is `slicefs
unmount <mountpoint>`, a SIGTERM, SIGINT or SIGHUP signal to the mount process,
or (on macOS) the unmount of the volume. The mount makes its last commit, gives
the lease back and deletes the branch. It then prints one line on stdout:

```
temp branch <id> removed; final commit <hash>
```

With `--json` the line is `{"final_commit": ..., "removed": true, "temp_branch": ...}`.
The commit stays in the store only until the collector runs. No ref names it
after the unmount, so `slicefs pin add` cannot keep it (it needs a ref that has
the commit). To keep the writes of a temp mount, make a tag while it runs:
`slicefs root commit <store> <id of the temporary branch> --snapshot --name <name>`.

When the mount does not end cleanly (a crash, or a failed final commit), the
branch stays, and the mount prints a note on stderr that tells the end time and
the command that keeps the branch. No mount opens a temporary branch again, so
the write log of a crash on it is not replayed: `root keep` keeps the last
commit of the branch only. The expiry pass deletes the branch after its end
time (see the section on expiry). A mount that was killed leaves its lease
record. Until plan 41-35 gives the engine a proof that the writer is dead, the
expiry pass, `root keep` and `root delete` say that the branch is mounted and
refuse it. Today `root keep` works after a clean stop with a failed final
commit, and after a stop where the lease was given back.

### Keep a temporary branch: `slicefs root keep <store> <ref> [--name N]`

```
slicefs root keep <store> <ref> --name <name>
```

The command makes the branch `<name>` (or a branch with a new ID when you give
no name) at the last commit of the temporary branch `<ref>`, with no end time,
and then deletes the temporary branch. It prints the ID of the new branch (with
`--json`, `{"id": ..., "target": ...}`). The new branch has the temporary
branch as its parent. Writes that a crash left only in the write log of the
temporary branch are not in the new branch.

The command refuses a ref that is not a temporary branch, and a temporary
branch that a mount holds (`... is held by a writer (a mount): unmount it
first`). A refused command makes nothing. `slicefs root set <ref> kind branch`
is refused like every `root set`.

## `slicefs root list <store>`

Shows all refs of the store. `--kind branch|tag|pin|temp` shows only one
kind.

The text output has one line for each ref, with these columns:

| Column | Value |
|---|---|
| `ID` | The shortest unique prefix of the ref ID (6 hex digits or more) that is not equal to a ref name |
| `KIND` | `branch`, `tag`, `pin` or `temp` |
| `NAME` | The `name` property, or `-` |
| `TARGET` | 12 hex digits of the target commit hash (digits 3 to 14; the first 2 digits are the tag of the hash) |
| `PARENT` | 12 hex digits of the parent commit hash, the same digits as for `TARGET`, or `-` |
| `CREATED` | The creation time, in UTC |
| `EXPIRES` | The expiry time, in UTC, or `-` |
| `WRITER` | The first 12 hex digits of the ID of the writer that holds the lease of the branch, or `-` when the branch has no writer. A tag or a pin has no writer. |
| `FLAGS` | `default` for the default branch; `mounted` when a mount holds the lock of the ref |
| `PROPS` | The properties other than `name`, `default` and `expires`, as `key=value`. A bad `expires` value shows here (see the section on expiry). |

Control characters in names and properties are escaped.

The writer comes from the lease of the branch. Only the lease keeps other
writers out of the branch. A clean unmount gives the lease back. The end of a
command that wrote the branch also gives the lease back. After that, the branch
has no writer. After a crash, the lease stays in the store until the next open
of the branch, or until the collector ends it. The JSON field `writer` has the
full ID of the writer, or `null`.

With the global flag `--json` (`slicefs --json root list <store>`), the
command prints one JSON object with a `schema` field and the full IDs and
full commit hashes.

`root list` never takes the store lock. When the request server of a mount
holds `ctl/server.lock`, the command asks the mount for its refs. Else it
reads the store. So it also runs while a mount or another command holds the
store (see the section on a mounted store).

`mounted` shows that a live process holds the lock file `roots/<id>.lock`
of the ref. A lock file with no holder is not `mounted`. A mount takes the
lock of the ref that it mounts for its whole life, and a crash frees it with
the process. A mount that is refused because another process holds the lock
stops with `ref <id> is mounted by another process; unmount it first`.

A read-only mount does not make the lock file. It takes
the lock (shared) only when the file `roots/<id>.lock` exists and can be
opened. When the file does not exist, `root list` shows a read-only mount as
not `mounted` (`"mounted": false` in the JSON). A mount of a store that this
release can only read holds the store lock (shared). A tag or a pin mount holds
a hold on its commit, so the collector keeps the objects of the commit. A
command that goes to a tag or pin mount is refused (see the section on a
mounted store).

A change in a read-only mount fails with `EROFS` (read-only file system).

## `slicefs root create <store> [--name N]`

Makes a new branch at a new commit of an empty tree (an empty root
directory, no parent), and prints the ID of the branch. With `--json`, it
prints the ID and the target commit hash.

A name must not be empty, must not start with `-`, must not contain a
control character, must be at most 255 bytes, and must not be the text of
an ID.

On a mounted store, the mount runs the command, and the output is the same.
The new branch is one synced record before the command returns. The commit
of the empty tree does not use the node store of the mount, so a write error
of the mount does not go to the command, and the next commit of the mount
still reports it. A tag or a pin mount refuses the command (see the section
on a mounted store).

If a crash left a write log that was not replayed, the command keeps the
log. The next mount replays it, and the new branch is kept.

### root create during a GC

During a GC of the mount the command works. The objects of the new commit
are written after the GC began, and a GC keeps each object that is written
while it runs. If a GC begins after these writes and before the record of
the branch, the command does not write the record; it makes the commit
again once, then writes the record. If a GC begins again in that second
try, the command stops with one of these messages, and it writes no record:

```
registry change refused: ref <id> (<name>): a GC is running and target <66 hex digits> is not the head and no ref names it; retry after the GC
registry change refused: ref <id> (<name>): the GC state changed before the write of the ref to target <66 hex digits> (a GC began or ran); retry later
```

The first message comes when a GC runs at the end of the second try, the
second when no GC runs then. The part `(<name>)` is there only when
`--name` is given. Run the command again.

## The `<ref>` argument

`root set`, `root unset`, `root clone`, `root delete`, `root log` and
`pin add --ref` take a ref as an argument. A ref of any kind matches. (`pin
rm` takes a pin only: see the section on `pin rm`.) The command looks for the
ref in this order:

1. A full ID (with hyphens, or 32 hex digits).
2. A name. A name can be on more than one ref.
3. A prefix of an ID of at least 6 hex digits. Hyphens in the prefix are
   ignored. A prefix matches refs of all kinds.

If more than one ref matches, the command stops and makes no change (see
[What a refused command writes](#what-a-refused-command-writes)). It lists the matches (full ID, kind and name) on stderr:

```
"x" is ambiguous; it matches:
  018f...  branch  x
  018f...  branch  x
```

Use the full ID, or a longer prefix. The list shows at most 20 matches.
Other errors:

```
no ref matches "nosuchref"
"abc12" is too short: an ID prefix needs at least 6 hex digits
```

`root set`, `root unset`, `root clone`, `root delete`, `pin add` and `pin
rm` change the store. When another command holds the store, they stop as
`root create` does. On a mounted store, the mount runs each of them, and
`root create` too (see the section on a mounted store). On a store that no
mount holds, they commit only when the write log is empty, as `root create`
does. `root
log` and `pin list` change nothing and have no such limit.

### What a refused command writes

A command that changes the store checks its arguments against the refs
before it opens the store. A refusal at this check writes nothing. There are
two exceptions:

- The command opens the store, and then the expiry pass runs (see the section
  on expiry). When the pass removes a ref, the command checks its arguments
  again. A refusal at this second check keeps the removals of the pass, and
  the command commits them as usual.
- A few checks run after the open: the check of the target of `pin add
  <commit>` (see the section on `pin add`), a limit of the registry (for
  example the size of the checkpoint), and the lock of the ref when a process
  takes it after the first check. A refusal at one of these checks writes no
  ref record of the command. The removals of the pass stay. The open can
  leave one new segment file with no record in it. The next commit removes
  that file.

## `slicefs root set <store> <ref> <key> [<value>]`

Sets one property of a ref. The ref keeps its target commit. No commit hash
changes and no object is written. The change is one synced record, so it is
durable when the command returns.

On success, the command prints `ref <id>: <key> set`. With `--json`, it
prints `{"id": ..., "key": ..., "value": ...}`, where `value` is the stored
value (`"1"` for `default`). The flag `--json` can be before or after the
arguments.

The keys have these rules:

| Key | Rule |
|---|---|
| `name` | Needs a value. The value follows the name rules of `root create`. `set <ref> name <new>` renames the ref. The option parser accepts a value that starts with `-`, and the name rules refuse it. |
| `default` | Takes no value. Only a branch can be the default branch. `set <ref> default` makes the ref the default and takes the property from the old default branch. |
| `expires` | Refused. Only `pin add --ttl` writes an expiry. `root unset <ref> expires` removes one. |
| `kind` | Needs the value `branch`. The kind of a ref is not a property, so the key is reserved. Only a temp ref can change its kind, and only to `branch`: `set <ref> kind branch` makes the temp ref a branch and removes its end time (see [Keep a temporary branch](#keep-a-temporary-branch)). Every other change of the kind is refused. |
| any other key | Needs a value. The key is 1 to 64 bytes. The value is at most 1024 bytes. A ref has at most 64 properties. |

Error messages:

```
the property name needs a value: root set <store> <ref> name <new name>
the name -bad is refused: a name must not start with '-' (a command would read it as an option)
the property default takes no value: root set <store> <ref> default
ref <id> is a tag: only a branch can be the default branch
the property expires is not set with root set: use pin add --ttl to make a pin that ends, and root unset <store> <ref> expires to remove an end time
the property kind needs a value: root set <store> <ref> kind branch
ref <id> is a branch: only a temporary branch can change its kind, and only to branch: root set <store> <ref> kind branch
a property key must be 1 to 64 bytes, this one is 65 bytes
the property note needs a value: root set <store> <ref> note <value>
a property value must be at most 1024 bytes, this one is 1025 bytes
```

If the change breaks another limit of the registry, the message is
`ref <id>: the change is refused: <reason>`. For example, a ref can have at
most 64 properties, and the reason is then `bad registry record: too many
properties`.

An error makes no change to the ref (see [What a refused command writes](#what-a-refused-command-writes)).

On a mounted store, the mount runs the command (see the section on a mounted
store). The output and the error messages are the same. The mount applies
the change to the ref as its registry has it at the time of the write. So a
commit of the mounted ref after the check and before the write does not make
the command fail.

### Keep a temporary branch

A temp ref ends after its end time: the expiry pass removes it, and the next GC
frees the data that only it holds. A mount makes such a ref when it keeps a head
that no ref names (see the section on a mount of a ref). The temp ref of a temp
mount has no end time while it is mounted. When that mount does not end
cleanly, the next writable mount with a clock that is not behind gives the ref
an end time (see [The end time of a temp ref that a mount
left](#the-end-time-of-a-temp-ref-that-a-mount-left)).
To keep a temp ref as a branch, run:

```
slicefs root set <store> <ref> kind branch
```

The command changes the kind of the ref from `temp` to `branch` and removes
the property `expires`. Both changes are in one record, so the ref is never a
branch that ends. The ref keeps its ID, its target, its parent, its creation
time and its name. The command stores no property named `kind`. It prints
`ref <id>: kind set`. With `--json`, it prints
`{"id": ..., "key": "kind", "value": "branch"}`.

The command refuses these changes, and a refused command writes nothing:

| Command | Message |
|---|---|
| `set <ref> kind` with no value | `the property kind needs a value: root set <store> <ref> kind branch` |
| `set <ref> kind <value>` with a value other than `branch` | `ref <id> is a temp: only a temporary branch can change its kind, and only to branch: root set <store> <ref> kind branch` |
| `set <ref> kind branch` for a branch, a tag or a pin | `ref <id> is a tag: only a temporary branch can change its kind, and only to branch: root set <store> <ref> kind branch` (`a branch` or `a pin` for those kinds) |

A tag or a pin never becomes a branch, so no command makes a read-only ref
writable. On a mounted store, the mount runs the command. So you can keep the
temp ref of a temp mount while the mount runs. The ref then stays at the
unmount (see [At the unmount](#at-the-unmount)).

## `slicefs root unset <store> <ref> <key>`

Removes one property of a ref. The ref keeps its target commit, as for
`root set`.

On success, the command prints `ref <id>: <key> removed`. With `--json`, it
prints `{"id": ..., "key": ..., "value": null}`.

`unset <ref> default` leaves the store with no default branch. The command
prints a second line that says so. Use `root set <store> <ref> default` to
set a default branch again.

`unset <ref> expires` removes the end time. The ref does not expire after
that.

`unset <ref> name` removes the name. The ref has no name after that, and a
command can select it only by its ID or an ID prefix.

If the ref does not have the property, the command stops and makes no
change (see [What a refused command writes](#what-a-refused-command-writes)):

```
ref <id> has no property <key>
```

`kind` is the kind of the ref, not a property, so `unset <ref> kind` is always
refused and writes nothing:

```
kind is the kind of the ref, not a property; a temporary branch becomes a branch with: root set <store> <ref> kind branch
```

On a mounted store, the mount runs the command, as for `root set`. The output
and the error messages are the same, and a commit of the mounted ref after the
check and before the write does not make the command fail.

## `slicefs root clone <store> <source> [--name N] [--kind branch|tag]`

Makes a new ref at the commit of `<source>` and prints its ID. `<source>`
can be a ref of any kind. The new ref is a branch by default. `--kind tag`
makes a tag. Other kinds are refused by the option parser (exit code 2).

The new ref has the target commit of the source as its target and as its
parent. The command copies no object, so it takes the same time for a small
store and for a large one.

The clone has no property of the source. It never has `default` or
`expires`. It has `name` only when `--name` is given. The name follows the
name rules of `root create`. The command does not check that the name is
unused. A name that two refs share is ambiguous when a command selects it.

After the clone, the two refs change independently. When the owner branch of
the store gets a new commit, the clone stays at the old commit.

If a crash left a write log for the source, the clone takes the last
committed state of the source. The next mount replays the log.

On a mounted store, the mount runs the command (see the section on a mounted
store). A clone of the mounted ref takes its last commit. The writes after
that commit are not in the clone. For the current state, run `slicefs root
commit <store>` first, then the clone.

With `--json`, the command prints `{"id": ..., "target": ...}`.

## `slicefs root delete <store> <ref> [--force]`

Deletes one ref and prints its last commit. The command frees no object.
Run `slicefs gc` to free the objects that no other ref holds (see [Space and
GC](#space-and-gc)). An exception is the branch that the head of the
store belongs to (on a store that no mount holds): its last commit
stays the head, and a GC keeps the head. The next mount keeps that state as a
temporary branch (see [A head that no ref names](#a-head-that-no-ref-names)).

On success, the command prints one line:

```
deleted <id> (<name>); last commit <66 hex digits>
```

A ref with no name has no `(<name>)` part. With `--json`, the command prints
`{"deleted": ..., "last_commit": ...}`. The option `--gc` is gone.

The command stops and deletes nothing in these cases (see
[What a refused command writes](#what-a-refused-command-writes)):

| Case | Message |
|---|---|
| A mount holds the lock of the ref | `ref <id> is mounted; unmount it first` |
| On a mounted store: the ref is the mounted ref, also with `--force` | `ref <id> is mounted; unmount it first` |
| The ref is the default branch | `ref <id> is the default branch; add --force to delete it` |
| The ref is the only branch | `ref <id> is the last branch; add --force to delete it` |
| Both | `ref <id> is the default branch and the last branch; add --force to delete it` |
| The ref is the owner branch and a crash left a write log | `ref <id> is the branch that the store head belongs to, and the store has a write log that a crash left; mount the store once so the log is replayed, then retry` |

A tag, a pin and a temp ref are never the last branch. `--force` removes the
three refusals about the default branch and the last branch. The other
refusals stay. The refusal about a write log comes only from the
command on a store that no mount holds: on a mounted store, the write log is
the live log of the mount.

The command checks the lock of the ref before it changes anything, and it
takes that lock for the delete. A writable mount holds the lock of its ref
for its whole life. A read-only mount holds the ref lock only when the lock
file exists (see the section on `root list`).

### root delete on a mounted store

On a mounted store, the mount runs the command (see the section on a mounted
store). The output is the same. The mount refuses the mounted ref with `ref
<id> is mounted; unmount it first`, also with `--force`: it compares the ID
of the ref with the ID of the mounted ref first, and it also checks the lock
of the ref. A tag or a pin mount refuses the command (see the section on a
mounted store).


### The owner branch and the default branch

The owner branch is the branch that the head of the store belongs to. On a
store that no mount holds, when you delete it, the command first commits the
head with no owner branch. The head commit does not change. Then it removes
the ref. On a mounted store, the owner branch is the mounted ref, and the
mount refuses it. The delete of the default branch removes the `default`
property first, then the ref. The command makes each step durable before the
next step. A crash between two steps leaves a store that `root list` reads.
If the store has no default branch then, `root set <store> <ref> default`
repairs it.

After a delete of the default branch, the store has no default branch. A mount
of it is refused until you set one (see the section on a store with no
default branch).

A clone keeps its data when the ref that it was made from is deleted. The GC
keeps the objects of every ref that is left.

If the GC fails after the delete, the ref is already gone, and the message
says so:

```
deleted <id>; last commit <hash>; but the GC failed: <reason>
```

## `slicefs root log <store> <ref>`

Shows the history of a ref. The command starts at the target commit of the
ref and follows the first parent of each commit. It does not follow other
parents. The newest commit is first.

The text output has one line for each commit. Two spaces separate the
columns:

| Column | Value |
|---|---|
| hash | 12 hex digits of the commit hash (digits 3 to 14; the first 2 digits are the tag of the hash) |
| time | The time of the commit, in UTC |
| node | The first 8 hex digits of the node that made the commit |
| message | The message of the commit, or `-` |

Control characters in a message are escaped.

A line looks like this:

```
43d7d5683da4  2026-11-30T23:32:53Z  e5e5a4cc  -
```

### The end of a chain: `(pruned)`

A commit holds only a weak link to its parents. A GC frees a commit that no
ref holds. So a parent can be gone, and this is normal. The command then
ends the chain and prints one last line, with the hash of the parent that is
gone:

```
(pruned) 43d7d5683da4
```

A commit object is more than one object in the store: a top object (its
hash) and the chunk that holds its bytes. A GC frees these objects one at a
time, so it can free the chunk of a parent and keep its top object for a
later GC. Such a parent is also gone: the command prints `(pruned)` for it.

A parent whose objects are all in the store but do not read (damaged data,
an unknown hash, a read error, bytes that are not a commit) is not
`(pruned)`. It is an error. The command stops with exit code 1 and this
message:

```
commit <66 hex digits> is in the store but does not read: <reason>
```

A parent that a ref names is never `(pruned)`; if it is gone, that is an
error. The same holds for the head commit of the store. Every GC keeps
these commits whole. If such a parent is not in the store, the command
stops with exit code 1 and this message:

```
commit <66 hex digits> is not in the store, but a ref or the head names it; run slicefs scrub
```

If it is gone only in part, the message is the `does not read` message
above.

The command reads the refs once, when it starts. On a mounted store, a
`root delete` and a GC can run while the command reads the chain. Then a
parent that a ref named at the start can be gone. So before the command
gives one of the two errors above, it reads the refs again, one time. If no
ref and not the head names the parent now, the command prints `(pruned)` for
it, and does not give an error. The command reads the refs again only in
this case, not for each commit.

The target commit of the ref is not a weak link: a GC keeps all of its
objects. If it is not in the store, the command stops with exit code 1 and
this message:

```
the target commit <66 hex digits> is not in the store; run slicefs scrub
```

If its top object is in the store but it does not read (also when one of its
objects is missing), the command stops with exit code 1 and the message
`commit <66 hex digits> is in the store but does not read: <reason>`.

Before the command gives one of these two errors, it reads the refs again,
one time. If the ref does not name the target commit now (a `root delete`,
or a commit that moved the ref, while the command ran on a mounted store),
the command stops with exit code 1 and this message:

```
the target commit <66 hex digits> is gone, and the ref no longer names it: the ref changed or was deleted while the log ran; run the command again
```

The other errors are the errors of the `<ref>` argument (see above). A line
that the command already printed stays on stdout when an error stops the
command.

### JSON output

With the global flag `--json` (`slicefs --json root log <store> <ref>`), the
command prints one JSON object:

```
{"schema":1,"ref":"<id>","commits":[{"commit":"<66 hex digits>","message":null,"node":"<32 hex digits>","time":1796081573}],"pruned":null}
```

`commits` has one object for each commit, newest first. The `commit` value
is the full hash of 66 hex digits. `message` is the text or `null`, `node`
is 32 hex digits, and `time` is in Unix seconds. `pruned` is the full hash
of the parent that is gone, or `null` when the chain ends at a first commit.
You can give a full hash of `commit` to `pin add` (see the section on `pin
add`).

The command writes the object as it reads the commits. If an error stops the
command after the first commit, the object still ends: `pruned` is `null`,
and an `error` field holds the message. The message is also on stderr, and the
exit code is 1:

```
{"schema":1,"ref":"<id>","commits":[...],"pruned":null,"error":"commit <66 hex digits> is in the store but does not read: <reason>"}
```

If an error stops the command before the first commit, stdout is empty.

### Scope

`root log` takes no lock. It also runs while a mount holds the store. It
reads the last committed state. The command writes each line as it reads the
commit and keeps one commit in memory, so a long chain needs no more memory
than a short one.

## `slicefs root commit <store> [<ref>] [-m MSG] [--snapshot [--name N]]`

Commits the current state of a branch or a temporary branch, and prints the
hash of the commit (66 hex digits). Without `<ref>`, the command commits the
default branch (on a mounted store: the mounted ref). A tag or a pin names a
fixed commit, so the command refuses it.

On a mounted store, the mount runs the command (see "On a mounted store"
below). If another command holds the store, the command stops with the
message in the section on `root create`.

A ref that no mount holds has no change that is not committed, except a write
log that a crash left. So the command does these steps, in this order:

1. If a crash left a write log, the command replays the log onto the ref that
   owns it and commits it, as a mount start does (see the section on the write
   log of a mount). The `Replayed` line goes to stderr, not to stdout. The
   command prints no `[pack]` sync lines. Only a mount prints them.
2. If a ref has reached its end time, and that ref is not the owner of the
   head and not the default branch, the command runs the expiry pass (see the
   section on expiry). Otherwise, the pass does not run. With `--snapshot`,
   the pass always runs.
3. With `--snapshot`, the command makes a tag at the target commit of the ref
   (see below).
4. The command prints the target commit of the ref.

When the log belongs to the ref of the command, the printed hash is the
commit of the replay. Its tree has the replayed writes, and `MSG` is its
message.

When there is no log, no ref has reached its end time and you do not give
`--snapshot`, the command does not open the store to write. It writes nothing
and prints the hash that the ref has. If you give `-m`, the message is not stored, and the command prints this
note on stderr:

```
note: ref <id> has no change since commit <66 hex digits>; the message is not stored
```

When the log belongs to another ref, the command replays the log onto that
ref and commits it with no message. If you give `-m`, the command prints this
note on stderr, and then the note above for the ref of the command:

```
note: the write log of ref <id> was replayed and committed with no message
```

For a log of a head that no ref names, the note says `of the detached head`
in place of `of ref <id>`.

The command prints the hash only after the commit is synced: the commit
object, the root record and the registry. A crash after the command returns
keeps the commit.

`-m MSG` (or `--message MSG`) gives the commit message. A message is at most
65536 bytes. An empty message is the same as no message: `root log` shows
`-` for it.

### On a mounted store

On a mounted store, the command goes to the mount (see the section on a
mounted store). The mount does these steps, in this order. A refusal in
steps 1 to 4 comes before the mount writes anything.

1. It checks `-m` and `--name` again, with the same messages.
2. It finds the ref. Without `<ref>`, the ref is the mounted ref.
3. It refuses a tag or a pin, with the message in "Errors" below.
4. On a tag or a pin mount, it refuses `--snapshot` (see below).
5. With `--snapshot`, or when a ref has reached its end time, it runs the
   expiry pass. The notes of the pass come back with the reply, and the
   command prints them on stderr.
6. It commits the ref (see below).
7. With `--snapshot`, it makes the tag at the commit of step 6, right after
   step 6, in the same request.

A refusal of the tag in step 7 (for example a limit of the ref registry, or
an error of the write log) comes after the commit of step 6. That commit
stays, and the error does not show its hash: `slicefs root log` shows it.

The mounted ref:

- The mount commits it with the same commit as the commit timer and the
  unmount. The mount replies after the commit object, the root record and
  the registry are synced, under each `--wal-strategy` (also `no-wal`). A
  crash of the mount after the reply keeps the commit.
- With no change, the reply is the hash that the ref has, and the mount
  writes nothing, except the removals of the expiry pass of step 5. A change
  is a change that is not committed, or a file that is open and has a write
  since its last flush.
- A file that is still open: the bytes that its handle wrote in order are in
  the commit. Bytes that are only in RAM (writes out of order, and a changed
  part of an old file) are not in the commit, as for the commit timer. A
  later commit takes them, at the latest the commit of the unmount.
- A change that leaves the tree as it was gives the same hash. The mount then
  writes one root record and no commit object. A file that you make and then
  remove is not such a change: the times of its folder change, so the mount
  makes a new commit.
- If the commit timer committed the change just before, the reply is that
  commit, `-m` is not stored, and the command prints the note in the
  section above (`has no change since commit`).

A ref other than the mounted one has no change that is not committed. The
reply is its target commit, and the mount writes nothing.

On a tag or a pin mount, `root commit` without `<ref>` names the mounted tag
or pin, so the command stops with the kind message in "Errors" below. With
another ref, the reply is its target. `--snapshot` makes a ref, and a tag or
a pin mount changes no ref, so the command stops with this message:

```
<store> is mounted read-only (ref <id>, a <kind>); a read-only mount changes no ref; unmount it, then run the command again
```

`<id>` and `<kind>` are the mounted ref and its kind (`tag` or `pin`).

If the unmount of the mount starts while the request runs, the mount does
not commit, and the command stops with this message:

```
the mount is ending; its final commit holds the writes; run root list after the unmount to see the commit
```

A mount with no ref (a head that no ref names) needs `<ref>`. Without it, the
command stops with this message:

```
the mount has no ref; give the ref: slicefs root commit <store> <ref>
```

The commit of the request waits for at most three commits: the commit that
the start of a GC makes, one other commit (for example of the commit timer),
and its own commit. While the request runs, the mount makes no other commit:
the commit timer and the start of a GC wait for the end of the request. So
the tag of `--snapshot` is at the commit that the command prints, also while
a GC runs. Each ref change of the request (a removal of the expiry pass, the
tag of `--snapshot`) waits for one sync of the write log. The request does
not wait for the rest of a GC.

### `--snapshot`

`--snapshot` makes a tag at the commit that the command prints, also when
there was no change. The tag has that commit as its target and as its
parent, as a tag of `root clone --kind tag`. The tag has the property `name`
only when you give `--name N`. The name follows the name rules of
`root create`. The command does not check that the name is unused.

With `--snapshot`, the command prints two lines: the commit hash, then the
ID of the tag.

`--name` needs `--snapshot`. Without `--snapshot`, the option parser refuses
`--name` (exit code 2), and the command writes nothing.

The tag is a new ref, so the expiry pass runs first, as for each command that
makes a ref (see the section on expiry). The command checks the name before
it writes anything, also before the replay of a write log.

### JSON output

With the global flag `--json`, the command prints one line:

```
{"ref":"<id>","commit":"<66 hex digits>","new":true,"tag":null}
```

`new` is `true` when the command wrote a new commit object for the ref, and
`false` when it printed the hash that the ref had. `tag` is the ID of the tag
of `--snapshot`, and `null` without `--snapshot`. The
`Replayed` line and the notes go to stderr, so stdout has only the JSON line.

### Errors

The command does these checks before it writes anything. If a check fails, the
command stops with exit code 1 and one of these messages:

```
the message is <n> bytes; a commit message is at most 65536 bytes
the name <name> is refused: <rule>
the store has no default branch; give the ref: slicefs root commit <store> <ref>
ref <id> is a tag: a tag or a pin names a fixed commit and takes no commit; commit a branch or a temporary branch
```

The rules of a name are in the section on `root create`. For a pin, the last
message says `is a pin`. The errors of the `<ref>`
argument are the same as for the other commands.

If the expiry pass removes the ref of the command (a ref that has reached its
end time, and is not the owner of the head and not the default branch), the
command stops with exit code 1 and this message. The replay and the removals
stay.

```
ref <id> has ended; the expiry pass removed it
```

## A store with no default branch

A store that has refs and no default branch is not mounted. `root delete
--force` of the default branch and `root unset <ref> default` leave a store
like this. A mount (read and write, or read only) stops with this message:

```
the store at <store> has no default branch. Name one with `slicefs root set <store> <ref> default`, then mount again.
```

`root set <store> <ref> default` works on such a store. A store with no refs
at all mounts as before.

## Pins

A pin is a ref of kind `pin`. It points at one commit and has no parent. A GC
keeps all objects of the commit of a pin: the tree, the files and the chunks.
Use a pin to keep an old state after a branch got new commits. `pin rm` removes the
pin. The next GC then frees the objects that no other ref holds.

A pin can have a name and an end time (`--ttl`). All other properties follow
the rules in the section on `root set`.

`pin add` and `pin rm` change the store. On a mounted store, the mount runs
them, and the output is the same (see the section on a mounted store). A tag
or a pin mount refuses them. On a store that no mount holds, they commit only
when the write log is empty. `pin list` never takes the store lock: it asks
the mount when one runs, as `root list` does.

## `slicefs pin add <store> <commit> [--name N] [--ttl T]`

## `slicefs pin add <store> --ref <ref> [--name N] [--ttl T]`

Makes a pin at a commit and prints the ID of the pin (a UUIDv7). With
`--json`, the command prints `{"id": ..., "target": ..., "expires_at": ...}`.
`target` is the full commit hash. `expires_at` is a number (Unix seconds) or
`null`.

| Argument | Use |
|---|---|
| `<commit>` | The full hash of a commit: 66 hex digits, in lower or upper case. A prefix is not accepted. `root log --json` and `root list --json` show full hashes. |
| `--ref <ref>` | Pins the commit that the ref has now. The ref can be of any kind. The rules for the ref are in the section on the `<ref>` argument. The pin does not move when the ref moves. |
| `--name N` | A name for the pin. The name rules are the rules of `root create`. |
| `--ttl T` | The time after which the pin ends (see below). |

Give a hash or `--ref`. The option parser refuses both and refuses neither
(exit code 2).

### `--ttl`

A TTL is a number and one unit, with no space: `s` (seconds), `m` (minutes),
`h` (hours), `d` (days) or `w` (weeks). The unit is one lower-case letter. The
number has digits only: no sign and no dot. Examples: `30m`, `24h`, `7d`,
`2w`. The TTL must be more than zero and at most 3650 days. The option parser
refuses a value that starts with `-` (exit code 2).

The command does not store the TTL. It stores the end time, which is the time
of the command plus the TTL, in Unix seconds, in the property `expires` (as
decimal text). `pin list` and `root list` show it in the column `EXPIRES`.
`root unset <ref> expires` removes it. After that time, the next command
that changes the store removes the pin (see the section on expiry).

### How the target is checked

With `--ref`, the target is the commit of a ref. The command does not read the
objects of the commit, so it takes the same time for a small store and for a
large one.

With a hash, the command first reads the object as a commit. If the object is
not a commit, or is not in the store, the command stops. Then, if the head of
the store or a ref has the hash as its target, the command makes the pin with no more checks. If not,
the command checks that the commit is whole: it reads every tree node,
manifest and content object of the commit, and every chunk. This reads the
full state of the commit, so it takes more time on a large store. On a state
of 1,000,000 files that share their content, this check took 7142.1 ms, in one
run in release mode (see
[Raw-hash ref verify](../research/ref-scale.md#raw-hash-ref-verify)). A store
with many distinct chunks takes longer. The pin is made only if all objects are
there. On a store that no mount holds, no GC runs while the command holds the
store, so a GC cannot change the store in the time of the check. On a mounted
store, the mount does the check, and a GC of the mount can run at the same
time (see the errors below).

### Errors

A message starts with `slicefs pin error: `. With `--json`, the command
prints `{"error": "<message>"}` on stderr. The exit code is 1.

| Case | Message |
|---|---|
| The hash is not 66 hex digits | ``<text> is not a commit hash: a commit hash is 66 hex digits; `slicefs root log --json` shows full hashes, or use --ref`` |
| A bad name | `the name <name> is refused: <rule>` (the rules are in the section on `root create`) |
| A bad TTL | `the TTL <text> is refused: <reason>` (see below) |
| The ref is not found, is ambiguous or is too short | The messages in the section on the `<ref>` argument |
| The object is not a commit, or is not in the store | `registry change refused: ref <id> (<name>): target <66 hex digits> is not a commit: <reason>` |
| The commit is not whole | `registry change refused: ref <id> (<name>): target <66 hex digits> is not whole in the store: <reason>` |
| A GC runs (see the note below) | `registry change refused: ref <id> (<name>): a GC is running and target <66 hex digits> is not the head and no ref names it; retry after the GC` |
| A GC began and ended in the time of the check (see the note below) | `registry change refused: ref <id> (<name>): the GC state changed before the write of the ref to target <66 hex digits> (a GC began or ran); retry later` |
| The store has 16,384 refs | `registry change refused: the registry holds 16384 refs, the most it can hold` |

The `<id>` in these messages is the ID that the pin would have. The command
did not store it. The part `(<name>)` is there only when `--name` is given.

The two messages about a GC come only on a mounted store, where a GC of the
mount can run at the same time as the command. While a GC runs, a hash that
the head and the refs do not name is refused with the first message. When a
GC began during the check and no GC runs at its end, the second message
comes. Run the command again after the GC. With `--ref`, or with a hash that
the head or a ref names, the command works during a GC.

The reasons of a bad TTL:

| TTL | Reason |
|---|---|
| empty | `a TTL is a number and one unit of s, m, h, d or w, for example 24h; this one is empty` |
| `7` | `a TTL needs a unit after the number: s, m, h, d or w, for example 24h` |
| `7D`, `5x` | `a TTL unit is one lower-case letter of s, m, h, d or w, for example 24h` |
| `d`, `+5s` | `a TTL is a number and one unit of s, m, h, d or w, for example 24h; the number is digits only` |
| `0s` | `a TTL must be more than zero` |
| `3651d` | `a TTL must be at most 3650 days` |

A refused command makes no pin. When the command refuses the hash, the
name or the TTL, it does so before it opens the store, and the segment files
stay as they were. A refusal of the ref of `--ref` also comes before the
open, but it can come after the expiry pass when the pass removed a ref (see
[What a refused command writes](#what-a-refused-command-writes)). When the check of the target refuses, the command has opened the
store, and it can leave one new segment file with no record in it. The next
commit removes that file.

## `slicefs pin list <store>`

Shows the pins of the store. It shows the same columns as `root list` (see
the section on `root list`) and prints the same JSON with `schema` 1, but
only for refs of kind `pin`. The ID prefix is unique among all refs of the
store, not only among the pins, and it is not equal to the name of any ref. A
pin has no `PARENT`. This is a line of the
text output:

```
ID           KIND  NAME  TARGET        PARENT  CREATED               EXPIRES               FLAGS  PROPS
01a22eea6e3  pin   keep  4322d5c236a3  -       2026-12-01T00:04:05Z  2026-12-08T00:04:05Z  -      -
```

`pin list` never takes the store lock. When the request server of a mount
holds `ctl/server.lock`, the command asks the mount for its refs. Else it
reads the store (see the section on a mounted store).

## `slicefs pin rm <store> <pin>`

Removes one pin and prints its commit. The command frees no object. The next
GC frees the objects that no other ref holds.

On success, the command prints one line:

```
removed pin <id>; commit <66 hex digits>
```

With `--json`, it prints `{"removed": ..., "commit": ...}`.

`<pin>` is a full ID, a name or an ID prefix of at least 6 hex digits, as in
the section on the `<ref>` argument. The command takes pins only. If the ref
that matches is a branch, a tag or a temp ref, the command stops and makes
no change (see [What a refused command writes](#what-a-refused-command-writes)):

```
ref <id> "<name>" is a branch; this command does not take that kind
```

When a name is on a pin and on a branch, the name selects the pin. Use `root
delete` to remove a ref of any kind.

The command tries the lock of the pin first, as `root delete` does. If a
mount holds it, the command stops with `ref <id> is mounted; unmount it
first` and makes no change (see the section on `root delete` for the lock
of a mount, and [What a refused command writes](#what-a-refused-command-writes)). The command removes the lock file after the removal.

On a mounted store, the mount runs the command, and the output is the same.
A tag or a pin mount refuses it (see the section on a mounted store).

The other errors are the errors of the `<ref>` argument.

## On a mounted store

A mount of a store that this release can write (a writable mount, and a tag
or a pin mount) has a request server. The root and pin commands use it to ask
the mount, because the mount keeps the refs in RAM while it runs.

### How a command chooses

Only `root commit` must choose how to run. It looks at `ctl/server.lock`:

- If the request server of a mount holds `ctl/server.lock`, the command goes to
  the mount.
- If no server holds it, the command runs on the store. If a write log that a
  crash left must be replayed, the command first takes the lease of the branch.
  If a writer of that branch is on another machine, the command stops with the
  busy text of the lease.
- If the request server of a mount has ended but the mount still holds its
  writer (the mount ends now), the command stops with this message. Run it
  again when the mount has ended:

  ```
  <store> is mounted and the mount is ending now: its final commit holds the writes; retry when the mount has ended
  ```
- If the command cannot read `ctl/server.lock` (for example, a mount of another
  user runs and `ctl/` has mode 0700), it cannot tell if a mount runs. Then it
  stops with this message:

  ```
  <store>/ctl/server.lock cannot be read (<cause>), so the command cannot tell whether a mount runs on this store; run it as the user of the mount
  ```

  `<cause>` is the error of the system, for example `Permission denied (os
  error 13)`.

No file in the store shows that a mount runs. A crash leaves nothing that a
command must remove. The lease of the branch tells the next open what to do.

### The lists

`root list` and `pin list` never take the store lock. When the request server
of a mount holds `ctl/server.lock`, they ask the mount for its refs. Else they
read the store. The output is the same in the two cases.

When they cannot read `ctl/server.lock`, they read the store, and they print
this note on stderr:

```
note: <store>/ctl/server.lock cannot be read (<cause>); the list shows the last committed state of the store
```

### The request files

The requests go through files in the folder `ctl/` of the store:

- The mount makes `ctl/` with mode 0700 when it starts, or sets that mode. If
  `ctl` is there and is not a folder, the mount stops with `<store>/ctl is not
  a directory; remove it, then mount again`. If `ctl/` belongs to a user
  other than the user of the mount, the mount stops with `<store>/ctl belongs
  to another user (uid <n>); remove it, then mount again`. `<n>` is the user
  ID of the owner.
- The server opens `ctl/server.lock` and writes its replies with no symlink
  followed. A `server.lock` that is not a regular file is removed at the
  mount start.
- A request is one file, named by a UUIDv7. The command writes
  `<id>.req.tmp` and renames it to `<id>.req`. The server renames it to
  `<id>.running`, runs it, writes `<id>.res.tmp` and renames it to
  `<id>.res`, then removes `<id>.running`. The command reads `<id>.res` and
  removes it.
- For `root list` and `pin list`, the server also writes the refs as raw
  bytes to `<id>.res.bin` (through `<id>.res.bin.tmp`), before `<id>.res`.
  The command reads this file and removes it too.
- The files hold JSON with `schema` 1. The command and the server look for
  files every 200 ms.
- One thread of the mount (`slicefs-ctl`) runs the requests, one at a time.
  It holds an exclusive `flock` on `ctl/server.lock` while it runs. A command
  sends a request only when that lock is held.

### When the mount ends first

A command waits for the answer with no time limit. Each time that it looks
for the answer, it also checks `ctl/server.lock`. When the lock is free
before the answer is there, the mount has ended (an unmount or a crash), and
the command stops with this message:

```
the mount of <store> ended before it answered request <store>/ctl/<id>.req; the request may or may not have run; root list shows the refs now
```

When none of the files of its request (`<id>.req`, `<id>.running` and
`<id>.res`) is in `ctl/`, the command stops with this message:

```
the files of request <store>/ctl/<id>.req are gone with no answer: a new mount start removed them, or the mount could not write its reply; the request may or may not have run; root list shows the refs now
```

That occurs when an unmount and a new mount start come inside one look (the
new mount start removed the request), or when the mount could not write its
reply (for example on a full disk). In the second case the mount still runs,
and it writes the cause on its stderr.

`root list` and `pin list` do not stop in these cases. They read the store,
and they print this note on stderr:

```
note: the mount of <store> gave no answer; the list shows the last committed state of the store
```

Ctrl-C stops the command, but the request stays, and the mount can still run
it. Then its reply (`<id>.res`, and `<id>.res.bin` for a list) stays in
`ctl/`, because no command reads it.
A `<id>.req.tmp` of a command that stopped before its rename also stays. The
next mount start removes these files.

At an unmount, the mount stops the request thread before its final commit.
The stop waits for the request that runs at that time, if there is one.

If the mount fails while it runs a request (a panic), the request thread
goes on with the next request, and the command stops with this message:

```
the mount failed while it ran request <id>: <cause>; the request may or may not have run; root list shows the refs now
```

### Files that a mount left

A mount start removes every file in `ctl/` except a regular `server.lock`
before it takes the server lock. So a request that a crashed mount left never runs.

### A store that this release can only read

A mount of such a store writes nothing, so it makes no `ctl/` and has no
request server. `root list` and `pin list` then read the store.

### The commands that run on a mounted store

Every root and pin command runs on a mounted store. `root list` and `pin
list` ask the mount for its refs. `root log` reads the last committed state.
A change of the refs (`root create`, `root
set`, `root unset`, `root clone`, `root delete`, `pin add` and `pin rm`) is
one synced record before the command returns, also under `--wal-strategy
no-wal`. `root commit` commits the mounted ref (see the section on `root
commit`).

A tag or a pin mount changes no ref. On such a mount, a command that changes
a ref (`root commit --snapshot`, `root create`, `root set`, `root unset`,
`root clone`, `root delete`, `pin add` and `pin rm`) stops with this message,
and writes nothing:

```
<store> is mounted read-only (ref <id>, a <kind>); a read-only mount changes no ref; unmount it, then run the command again
```

### How long a request waits

The request thread of the mount (`slicefs-ctl`) is not the GC thread, so no
request waits for a whole GC. The thread runs the requests one at a time, in
the order of their IDs (a UUIDv7 ID sorts by time). So a request also waits
for the requests before it. The server and the command look for files every
200 ms. These are the other waits:

- `root commit` waits for at most three commits: the commit that the start
  of a GC makes, one other commit (for example the commit of the commit
  timer), and its own commit.
- A change of the refs (`root create`, `root set`, `root unset`, `root
  clone`, `root delete`, `pin add`, `pin rm`, and the tag of `root commit
  --snapshot`) waits for at most one commit and one sync of its record.
  The expiry pass of the command (see "Expiry") adds one such wait for each
  ended ref that it removes. Two requests wait more:
  - `root delete --force` of the default branch writes two synced records:
    the removal of the property `default`, then the removal of the ref. Each
    one waits for at most one commit and one sync.
  - `root create` makes a commit of an empty tree before its record. That
    commit syncs the chunk store of the mount, so it also waits for the
    pack data of the mount that is not synced yet. When a GC begins during
    that commit, the command makes the commit one more time.
- `root commit`, `root clone` and `pin add --ref` stop the commits of the
  mount from the read of a commit to the write of the ref at that commit:
  the commit timer and the start of a GC wait for the end of the request.
  So the clone, the pin and the tag of `--snapshot` are at the commit that
  the command read, and the mount does not read the state of that commit
  to write them, also while a GC runs.
- `pin add <commit>` of a hash that no ref names reads every object of the
  state of that commit before it writes the pin, with no lock held. On a
  large state this takes a long time. It reads that state one time, or two
  times when a GC begins and ends during the first read. When a GC of the
  mount runs at the start, the command does not read the state: it stops at
  once with the `a GC is running` message. When a GC begins during a read
  and still runs at its end, the command stops after the read with the same
  message (see the errors of `pin add`).
- `root create` works during a GC (see "root create during a GC").
- `root list` and `pin list` wait for no commit and no GC: the mount
  copies the refs that it holds in RAM.
- An unmount waits for the request that runs at that time, then makes its
  final commit.

## Expiry

A ref has an end time when it has the property `expires` (Unix seconds).
`pin add --ttl` writes it. A ref of any kind can have it, for example a temp
ref. The expiry pass removes the refs that have ended. Each removal is one
`RefDel` record, which is on disk when the removal is done. The lock file of
a removed ref is removed too. The pass does not free objects: the next GC
does that.

### When the pass runs

The pass runs at the start of each command that changes the store:
`root create`, `root set`, `root unset`, `root clone`, `root delete`,
`pin add` and `pin rm`. It runs after the command has the store lock and has
opened the store, and before the command changes anything. Two more places
run the pass: a mount start and an offline `slicefs gc` (see below).
`root commit` runs the pass after the replay of a write log, and only when a
ref has reached its end time, so a `root commit` with no change writes
nothing. With `--snapshot`, `root commit` makes a ref, so it always runs the
pass. On a mounted store, the mount runs the pass of `root commit` with the
same rule (not on a tag or a pin mount), and the command prints the notes of
the pass on stderr. The mount also runs the pass of `root create`, `root set`, `root
unset`, `root clone`, `root delete`, `pin add` and `pin rm`, as an offline
command does, and the command prints the notes. No other command runs the
pass.

`root list`, `root log` and `pin list` never remove a ref. A pin that has
ended stays in their output, with its end time in the column `EXPIRES`, until
a command that changes the store removes it.

When the pass has removed a ref, the command checks its arguments again
against the refs that are left. If the command names a ref that the pass
removed, it stops with exit code 1 and this message (the text of the `<ref>`
argument):

```
no ref matches "<ref>"
```

The removals stay. The command prints one note on stderr for each removed ref:

```
note: removed expired ref <id> (<name>)
```

`<name>` is `-` when the ref has no name.

### At mount start and in `gc`

A writable mount runs the pass at its start, after it has replayed the write
log. A read-only mount does not run the pass. The mount
holds the lock of its own ref, and the pass skips that ref.

After the pass, a writable mount gives an end time of 24 h to each temp ref
that has none, that it does not open, and whose lock no process holds. It uses
the time of the pass. A temp ref with an end time and a held temp ref do not
change. A read-only mount, and a writable mount whose clock is behind, do not do
this step (see [The end time of a temp ref that a mount
left](#the-end-time-of-a-temp-ref-that-a-mount-left)).

An offline `slicefs gc` runs the pass after it has the store lock and before
it takes the roots of the GC. So the GC frees in the same run the objects that
only an ended ref held. The command opens the store for the pass only when a
ref can be removed. An ended owner or default branch does not count, because
the pass never removes them. A GC that a mount runs does not run the pass.

When a ref can be removed and the store has a write log that no mount
replayed (a crash left it), `gc` does not run the pass. It prints this note
on stderr and runs the GC with the refs that the store has:

```
note: expiry skipped: the store has a write log that no mount has replayed; mount the store once, then run the GC again
```

The next mount start replays the log and then runs the pass.

The pass must write to the store. If the pass fails, for example because the
disk is full, `gc` does not stop. It prints this note on stderr and runs the
GC with the refs that the store has:

```
note: expiry skipped: <reason>; the GC runs with the refs that the store has
```

A ref that the pass removed before the failure stays removed. A ref that it
did not remove stays, and the GC keeps its objects. The next `gc` or the next
command that changes the store tries the pass again.

### One time for each pass

A command reads the clock once. It uses that one time as the time of the pass
and as the time of its own work, for example the creation time of a new ref.
A ref has ended when its end time is equal to that time or lower.

### A bad `expires` value

A command never writes an `expires` value that is not decimal Unix seconds:
`root set` refuses the key, and `pin add --ttl` writes the number itself. A
damaged record or a record made by another program can still hold a bad
value. The store still loads with such a value. The ref with it never
ends. `root list` and `pin list` show `-` in the column `EXPIRES` and the
value in the column `PROPS`, and the JSON has `"expires_at": null`. Each
expiry pass prints this note on stderr for the ref:

```
note: ref <id> (<name>) has a bad expires value; it never ends; remove the value with: root unset <store> <id> expires
```

Until you remove the value, a command that writes this ref again is refused
with `ref <id>: the change is refused: bad registry record: the expires
property must be decimal Unix seconds`. These commands are `root set`, `root
unset` of another key, and `root delete` of the default branch.
`root unset <store> <ref> expires` works, and so do `root delete` of a ref
that is not the default branch, a mount and `gc`.

### When the clock is behind

The registry keeps the highest time that it has seen. Each commit and each
pass raises it, and nothing lowers it. When the clock of a command shows a
time that is lower than this time, the clock was probably set back. The pass
then removes nothing, and the command prints this note on stderr:

```
note: expiry skipped: the clock (<UTC time>) is behind the newest time this store has seen (<UTC time>); ended refs stay until the clock passes it
```

The command does its own work as usual. A command that changes the store and a
writable mount start show the note each time, also when no ref has ended.
Offline `gc` shows it only when a ref can be removed (see the section on
mount start and `gc`). The refs that have ended are removed by the first command
after the clock reaches the highest time. A pass at the highest time itself
is not behind.

A writable mount whose clock is behind also gives no end time to a temp ref:
not to a temp ref that a mount left, and not to the temporary branch that keeps
a head that no ref names. The first writable mount with a clock that is not
behind gives them an end time of 24 h after its start (see [The end time of a
temp ref that a mount left](#the-end-time-of-a-temp-ref-that-a-mount-left)).

The check does not find a clock that was set forward before the first pass:
a pass at that time removes every ref that has ended until then.

### What the pass never removes

- The owner: the branch that the head of the store belongs to.
- The default branch.
- A ref whose lock file (`roots/<id>.lock`) a process holds. A mount holds
  the lock of its ref (see the section on `root list`).

The pass prints one note on stderr for each such ref, and the ref stays:

```
note: expired ref <id> (<name>) stays: the store is attached to it
note: expired ref <id> (<name>) stays: it is the default branch
note: expired ref <id> (<name>) stays: it is mounted
```

The pass tries the ref again at the next command. To remove an owner or a
default branch, use `root delete --force`.

### The commit

After the pass, the command commits as usual, and the commit saves the time
of the pass. When the store has a write log that a crash left, the command
makes no commit (see the section on `root create`). The removals are on disk
as records, and the next mount keeps them. At mount start the removals are
records too, and the next commit of the mount saves them.

## Space and GC

A command that deletes a ref (`root delete`, `pin rm`, the expiry pass) does
not free an object at once. The engine collector frees the objects that no ref
and no running mount can reach. The option `root delete --gc` is gone.

Run the collector with `slicefs gc <store> [--grace SECS] [--name-grace SECS]
[--for SECS]`. The command does these steps:

1. It runs the expiry pass.
2. It ends the lease of each branch whose writer is dead on this machine.
3. It runs rounds of the collector until one round does nothing. With `--for`,
   it then runs rounds for that number of seconds more.

Each round prints one line:

```text
gc: freed 3 packs, 4228269 bytes; copied 102 bytes; expired 0; names freed 0; damaged 0; missing 0
```

| Field | Meaning |
|---|---|
| `freed` | The packs and bytes that the round deleted. |
| `copied` | The bytes of live data that the round copied to new packs. |
| `expired` | The dead writers and readers that the round ended. |
| `names freed` | The deleted names that can be used again. |
| `damaged` | The packs that do not read. |
| `missing` | The live objects that no pack has. |

The options are:

- `--grace SECS`: the time between the choice of a pack and its delete. The
  default is 0. A reader with no hold can go on that long after its ref is
  deleted.
- `--name-grace SECS`: the time that the name of a deleted tag or branch stays
  taken. The default is 24 hours.
- `--for SECS`: the time to go on with rounds after a round did nothing.

The command takes no lock. It is safe when a mount of this machine or of
another machine runs. When another collector runs, the round prints `gc:
another collector runs; this round is skipped`. This is not an error. The
command refuses to run only when a reader that holds nothing runs: a read-only
mount of a store that this release can only read, or `slicefs rehash`. The
exit status is 1 when a pack does not read or a live object has no pack. Then
run `slicefs scrub`.

A mount can run the collector. `slicefs mount --gc-interval SECS` runs one
round every SECS seconds, in a thread. The value 0 is the default, and it
means off. Only a mount that writes runs the thread. A tag mount, a pin mount
and a read-only mount do not run it. The thread prints a line only when a round
does work, when another collector runs, or when a round fails. After a failed
round, the store is whole, and the next round goes on. An unmount does not wait
for a round that runs.

A pin keeps all files of its commit through every GC, also when the branch that
made the commit has new commits.

A pin made from a hash checks the whole state first (see the section on `pin
add`).

## After a crash

A crash can leave a write log that no mount has replayed. The commands that
change the store still work on such a store. They keep the log and make no
commit. The next mount, of any ref, replays the log onto the ref that owns it and
commits it, then opens the ref that was asked for (see the section on the write
log of a mount). `slicefs root commit <store>` replays the log without a mount
(see the section on `root commit`). Two commands need a replay of the log first,
by one mount or by `root commit`: `root delete` of the
owner branch of the head. `root list`, `root log` and `pin list` read the last committed state.

After a crash of a temp mount, the next mount replays the log onto the temp ref
and commits it. The next writable mount with a clock that is not behind then
gives the temp ref an end time of 24 h after its start (see [The end time of a
temp ref that a mount left](#the-end-time-of-a-temp-ref-that-a-mount-left)).

## Exit status

| Code | Meaning |
|---|---|
| 0 | The command worked. |
| 1 | The command was refused or failed. The message on stderr says why. |
| 2 | The command line is wrong: an unknown option, a missing argument or a bad value of `--kind`. |

A closed stdout is not an error. When the reader of stdout stops, for example
`head -1` in `slicefs root list <store> | head -1`, the command stops its
output and exits with code 0. A command that changes the store prints only
after its change, so the change is done at that time.
