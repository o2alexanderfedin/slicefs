# Roots and refs

A SliceFS store keeps a registry of refs. A ref has an ID (a UUIDv7), a
kind (`branch`, `tag`, `pin` or `temp`), a target commit, a creation time,
an optional parent commit and properties (for example `name`). GC keeps the
objects of every ref target.

This page describes the `root` commands that this release has. Other
commands (set, clone, delete, log and the `pin` commands) come in later
releases.

## `slicefs root list <store>`

Shows all refs of the store. `--kind branch|tag|pin|temp` shows only one
kind.

The text output has one line for each ref, with these columns:

| Column | Value |
|---|---|
| `ID` | The shortest unique prefix of the ref ID (6 hex digits or more) |
| `KIND` | `branch`, `tag`, `pin` or `temp` |
| `NAME` | The `name` property, or `-` |
| `TARGET` | The first 12 hex digits of the target commit hash |
| `PARENT` | The first 12 hex digits of the parent commit hash, or `-` |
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
