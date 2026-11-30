# Roots and refs

A SliceFS store keeps a registry of refs. A ref has an ID (a UUIDv7), a
kind (`branch`, `tag`, `pin` or `temp`), a target commit, a creation time,
an optional parent commit and properties (for example `name`). GC keeps the
objects of every ref target.

This page describes the `root` commands that this release has. The `pin`
commands come in a later release.

## `slicefs root list <store>`

Shows all refs of the store. `--kind branch|tag|pin|temp` shows only one
kind.

The text output has one line for each ref, with these columns:

| Column | Value |
|---|---|
| `ID` | The shortest unique prefix of the ref ID (6 hex digits or more) |
| `KIND` | `branch`, `tag`, `pin` or `temp` |
| `NAME` | The `name` property, or `-` |
| `TARGET` | 12 hex digits of the target commit hash (digits 3 to 14; the first 2 digits are the tag of the hash) |
| `PARENT` | 12 hex digits of the parent commit hash, the same digits as for `TARGET`, or `-` |
| `CREATED` | The creation time, in UTC |
| `EXPIRES` | The expiry time, in UTC, or `-` |
| `FLAGS` | `default` for the default branch; `mounted` when a mount holds the lock of the ref |
| `PROPS` | The properties other than `name`, `default` and `expires`, as `key=value` |

Control characters in names and properties are escaped.

With the global flag `--json` (`slicefs --json root list <store>`), the
command prints one JSON object with a `schema` field and the full IDs and
full commit hashes.

`root list` takes no lock. It also runs while a mount holds the store.

`mounted` shows that a live process holds the lock file `roots/<id>.lock`
of the ref. A lock file with no holder is not `mounted`. In this release,
`mount` does not take this lock yet, so a mounted store shows no `mounted`
flag.

## `slicefs root create <store> [--name N]`

Makes a new branch at a new commit of an empty tree (an empty root
directory, no parent), and prints the ID of the branch. With `--json`, it
prints the ID and the target commit hash.

A name must not be empty, must not start with `-`, must not contain a
control character, must be at most 255 bytes, and must not be the text of
an ID.

The store must not be mounted. If a mount or another command holds the
store, the command stops with this message:

```
<store> is in use: it is mounted, or another command runs now. Root and pin commands change a store only while it is not mounted; changes on a mounted store come in a later release.
```

If a crash left a write log that was not replayed, the command keeps the
log. The next mount replays it, and the new branch is kept.

## The `<ref>` argument

`root set`, `root unset`, `root clone`, `root delete` and `root log` take a
ref as an argument. A ref of any kind matches. The command looks for the ref
in this order:

1. A full ID (with hyphens, or 32 hex digits).
2. A name. A name can be on more than one ref.
3. A prefix of an ID of at least 6 hex digits. Hyphens in the prefix are
   ignored. A prefix matches refs of all kinds.

If more than one ref matches, the command stops and writes nothing. It
lists the matches (full ID, kind and name) on stderr:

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

`root set`, `root unset`, `root clone` and `root delete` change the store,
so the store must not be mounted. The message when a mount or another
command holds the store is the same as for `root create`. They commit only
when the write log is empty, as `root create` does. `root log` changes
nothing and has no such limit.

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
| any other key | Needs a value. The key is 1 to 64 bytes. The value is at most 1024 bytes. A ref has at most 64 properties. |

Error messages:

```
the property name needs a value: root set <store> <ref> name <new name>
the name -bad is refused: a name must not start with '-' (a command would read it as an option)
the property default takes no value: root set <store> <ref> default
ref <id> is a tag: only a branch can be the default branch
the property expires is not set with root set: use pin add --ttl to make a pin that ends, and root unset <store> <ref> expires to remove an end time
a property key must be 1 to 64 bytes, this one is 65 bytes
the property note needs a value: root set <store> <ref> note <value>
a property value must be at most 1024 bytes, this one is 1025 bytes
```

If the change breaks another limit of the registry, the message is
`ref <id>: the change is refused: <reason>`. For example, a ref can have at
most 64 properties, and the reason is then `bad registry record: too many
properties`.

An error writes nothing.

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

If the ref does not have the property, the command stops and writes
nothing:

```
ref <id> has no property <key>
```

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

With `--json`, the command prints `{"id": ..., "target": ...}`.

## `slicefs root delete <store> <ref> [--force] [--gc]`

Deletes one ref and prints its last commit. The command frees no object. The
next GC frees the objects that no other ref holds. With `--gc`, the command
runs a GC on the store after the delete.

On success, the command prints one line:

```
deleted <id> (<name>); last commit <66 hex digits>
```

A ref with no name has no `(<name>)` part. With `--gc`, a second line follows
with `GC: ` and the counts of the GC. With `--json`, the command prints
`{"deleted": ..., "last_commit": ..., "gc": ...}`. The value of `gc` is the
text of the GC counts with `--gc`, and `null` without it.

The command stops and writes nothing in these cases:

| Case | Message |
|---|---|
| A mount holds the lock of the ref | `ref <id> is mounted; unmount it first` |
| The ref is the default branch | `ref <id> is the default branch; add --force to delete it` |
| The ref is the only branch | `ref <id> is the last branch; add --force to delete it` |
| Both | `ref <id> is the default branch and the last branch; add --force to delete it` |
| The ref is the owner branch and a crash left a write log | `ref <id> is the branch that the store head belongs to, and the store has a write log that a crash left; mount the store once so the log is replayed, then retry` |
| `--gc` and a crash left a write log | `--gc is refused: the store has a write log that a crash left; mount the store once so the log is replayed, then retry` |

A tag, a pin and a temp ref are never the last branch. `--force` removes the
three refusals about the default branch and the last branch. The other
refusals stay.

In this release, a mount does not take the lock of its ref yet, so the check
for a held lock does not see a mount. The store lock still refuses the
command while a mount holds the store (see the message in the section on
`root create`).

The owner branch is the branch that the head of the store belongs to. When
you delete it, the command first commits the head with no owner branch. The
head commit does not change. Then it removes the ref. The delete of the
default branch removes the `default` property first, then the ref. The
command makes each step durable before the next step. A crash between two
steps leaves a store that `root list` reads. If the store has no default
branch then, `root set <store> <ref> default` repairs it.

After a delete of the default branch, the store has no default branch. A mount
of it is refused until you set one (see the next section).

A clone keeps its data when the ref that it was made from is deleted. The GC
keeps the objects of every ref that is left.

If the GC fails after the delete, the ref is already gone, and the message
says so:

```
deleted <id>; last commit <hash>; but the GC failed: <reason>
```

The store must not be mounted, as for the other commands that change a
store.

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

An object that is in the store and does not read is not `(pruned)`. It is
an error. The command asks the store if the parent is there before it reads
the parent. For a parent that is there and does not read, it stops with exit
code 1 and this message:

```
commit <66 hex digits> is in the store but does not read: <reason>
```

If the target commit of the ref is not in the store, the command stops with
exit code 1 and this message:

```
the target commit <66 hex digits> is not in the store; run slicefs scrub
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
A later release can use the full hash for `pin add`.

### Scope

`root log` takes no lock. It also runs while a mount holds the store. It
reads the last committed state. The command writes each line as it reads the
commit and keeps one commit in memory, so a long chain needs no more memory
than a short one.

## A store with no default branch

A store that has refs and no default branch is not mounted. `root delete
--force` of the default branch and `root unset <ref> default` leave a store
like this. A mount (read and write, or read only) stops with this message:

```
the store at <store> has no default branch. Name one with `slicefs root set <store> <ref> default`, then mount again.
```

`root set <store> <ref> default` works on such a store. A store with no refs
at all mounts as before.
