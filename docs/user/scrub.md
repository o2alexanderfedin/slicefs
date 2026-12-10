# Check a store with scrub

`slicefs scrub` checks every stored object and lists the files that a bad
object damages.

On this page, the **live root** is the last commit of the branch of this host
(the global option `--branch NAME` names another branch). The **refs** are
all the branches, tags, pins and temp branches of the store (see
[Branches, tags and pins](roots.md)).

## What scrub does

Scrub has two passes.

1. **The check pass.** Scrub opens one reader for each distinct commit: the
   commit of the live root and the commit of each ref. A commit that two refs
   name has one reader. When the store can be written, the reader has a hold,
   so a GC cannot free the commit during the scrub. Scrub renews the hold.
   Scrub follows the links from the commit object to the root record, the
   map nodes, the manifest pages and the file nodes. It reads each node
   one time for each commit. It sorts the chunk IDs in temp files. Then it
   reads each unique chunk one time. Each read checks the CRC of the record
   and the hash of the data. A parent commit that a GC removed is not damage.
   Scrub does not read parent commits, so it does not report a missing
   parent. A bad object is `missing` (no pack has it), `damaged` (its bytes
   do not match its ID) or `I/O` (the store did not answer the read).
2. **The path pass.** This pass runs only when the check pass finds damage.
   Scrub walks the directories of the tree of the live root. Then it walks the
   tree of each ref, in ID order. It walks each distinct tree one time. A
   ref whose tree is the tree of the live root or of an earlier ref adds no
   walk. It prints the paths of the files that use each bad object, and the
   root of each path. When the report holds 10,000 uses, scrub does not walk
   the remaining trees. The report then says that the list is cut.

Before the two passes, scrub reads the root node of each distinct tree: the
tree of the live root and the tree of each ref. The line `Roots verified`
gives the count.

Scrub opens the store only to read it. It does not change the data of the
store. It does not repair damage. A hold is a lease record in the store.
When the store header has a node id and this machine has a boot id, the
hold also has a lock file `lease+<id>.lock` in the journal folder of this
machine. Scrub removes the record and the file at the end. Its sorter can write temp files below
`<store>/local/scratch/scrub` (for an S3 store, below the folder of the store
in `--local-dir`). Scrub removes these files at the end.

## When to run it

- After a crash or a power loss.
- After a disk error, for example an I/O error in the system log.
- Before you remove a backup of the files in the store.
- From time to time. A bad disk sector can stay hidden until a program
  reads it.

## Run time and memory

- Scrub reads every stored object one time. In our test, scrub read at
  33.7 MB/s (a store of 205.6 MiB with 300,000 small files) and
  37.5 MB/s (a store of 16.4 MiB with 30,000 small files). See the section
  "Scrub (#210)" of [the memory research](../research/gc-memory.md).
- The path pass runs only after scrub finds damage. It reads every manifest
  again, for the live root and for each distinct tree of the refs, but no
  chunk data. It also reads the extended attributes of each file. In our
  tests, a scrub that found damage took 2 to 3.6 times as long as a clean
  scrub.
- A store with many refs and damage takes one walk for each distinct tree.
  Refs on the same commit, or on commits with the same tree, add no walk.
- The memory of the scrub does not grow with the store. Scrub keeps at most
  1,000,000 node IDs in memory. When that set is full, scrub empties it.
  Then scrub reads a node again when it sees that node again. The chunk IDs are in temp files,
  not in memory. In a test with 2,000,000 objects, the process grew by less
  than 64 MiB during the scrub.
- An object that two commits share is read one time for each commit. A store
  with many refs on different commits takes one walk for each commit.

## How to run it

```text
slicefs scrub <store>
slicefs --json scrub <store>
```

| Option | Help text |
|---|---|
| `<STORE>` | Path to the SliceFS block store directory |
| `--json` | Output structured JSON instead of human-readable text |
| `-h, --help` | Print help (see a summary with '-h') |

The global option `--branch NAME` sets the branch of the live root. The other
global options of `slicefs --help` also apply.

Scrub takes no lock of the store. Thus you can run it on a mounted store. For
each branch that has a writer (a lease), scrub prints this warning on stderr:

```text
Warning: branch <name> has a live writer; its newest changes may not be committed yet
```

With `--json`, the warning is one JSON line on stderr, for example
`{"warning":"branch <name> has a live writer; its newest changes may not be committed yet"}`.

Scrub does not check writes that are not committed yet. For a full check,
unmount the store first.

## The output

A clean store:

```text
SliceFS Scrub Report
====================
Roots verified   : 1
Corrupted roots  : 0
Status           : clean
Mounted          : no
Saturated blocks : 0
Objects verified : 42
Bad objects      : 0
```

A store with one bad chunk. The file `/d00000/f5` uses it in the live root:

```text
SliceFS Scrub Report
====================
Roots verified   : 1
Corrupted roots  : 1
Status           : damaged
Mounted          : no
Saturated blocks : 0
Objects verified : 41
Bad objects      : 1

Damaged objects
---------------
1e5ce74d0ddf315f4c  damaged: damaged data: object ObjectId(1e:5ce74d0ddf315f4c)
  via live
  live: /d00000/f5
```

A store with one bad chunk that only the tag `v1` holds. The live root does
not have the file `/big.bin`. The tree of the tag has it:

```text
SliceFS Scrub Report
====================
Roots verified   : 2
Corrupted roots  : 1
Status           : damaged
Mounted          : no
Saturated blocks : 0
Objects verified : 37
Bad objects      : 1

Damaged objects
---------------
1ebf3b7fc3bf6e07c3  damaged: damaged data: object ObjectId(1e:bf3b7fc3bf6e07c3)
  via ref 018bcf (v1)
  ref 018bcf (v1): /big.bin
```

Then scrub writes `slicefs scrub error: scrub found damage: N bad
object(s), M error(s)` to stderr.

Each line `via <root>` below a bad object names a root whose commit reaches
the object: `live`, or `ref <short ID> (<name>)`. A line shows at most 8 roots.

The other lines below a bad object are the uses of it:

- `live: <path>` is a file of the live root.
- `ref <short ID> (<name>): <path>` is a file of the tree of a ref.
  `<short ID>` is the shortest unique prefix of the ref ID, as `root list`
  shows it. A ref with no name has no ` (<name>)` part. When the live root
  and a ref, or two refs, have the same tree, scrub walks the tree one time.
  The line then names the live root, or else the first of the refs in ID order.
- ` (xattr <name>)` at the end: the value of that extended attribute uses
  the object. The file content does not use it.
- ` (listing incomplete below here)` at the end: scrub cannot read that
  directory. Thus the files below it are not listed.
- `metadata` in place of the object ID: a metadata node that scrub cannot
  read. The line below it gives the path where the walk stopped.
- Each name of a hard-linked file is its own line.
- `(N more files not listed)`: there are more uses than the report keeps.
  When the report is cut (`The list is cut: ...`), scrub can stop the walk
  of the trees early. Then N counts only the uses in the trees that scrub
  walked. There can be more uses.

### JSON fields

With `--json`, scrub prints one JSON object to stdout.

| Field | Type | Meaning |
|---|---|---|
| `roots_verified` | number | The root nodes read with no error: the tree of the live root and each distinct tree of the refs |
| `corrupted_roots` | number | The roots (the tree of the live root and each distinct tree of the refs) where scrub found at least one problem. A lower bound when `damaged_truncated` is true: the trees that the path pass did not walk are not counted |
| `status` | string | `clean` or `damaged` |
| `mounted` | bool | True if the store was mounted |
| `errors` | list of strings | Other errors; at most 1,000 lines, then one line with the count not listed |
| `saturated_blocks` | number | Blocks whose refcount is at its highest value. GC does not use refcounts. GC removes a block when no file or ref uses it |
| `objects_verified` | number | The objects read with no error |
| `bad_objects` | number | All bad objects found, also the ones not listed |
| `damaged` | list | The bad objects (at most 10,000), then the metadata entries (at most 1,000) |
| `damaged[].object` | string or null | The full object ID in hex; `null` for `unreadable metadata` |
| `damaged[].error` | string | `missing`, `damaged`, `I/O` or `unreadable metadata` |
| `damaged[].via` | list of strings | The roots whose commit reaches the object (`live` or `ref <short ID> (<name>)`, at most 8). Not in the JSON for `unreadable metadata` |
| `damaged[].detail` | string | The error text |
| `damaged[].files` | list | The uses of the object (at most 10,000 in the whole report) |
| `damaged[].files[].root` | string | `live` (the tree of the live root) or `ref` (the tree of a ref) |
| `damaged[].files[].ref` | string | Only for `ref`: the full ref ID, as `root list --json` prints it in `id` |
| `damaged[].files[].version` | null | Always `null` |
| `damaged[].files[].path` | string | The path from the root directory. It starts with `/` |
| `damaged[].files[].xattr` | string | Only for an xattr value: the name of the xattr |
| `damaged[].files[].incomplete` | bool | Only when true: the files below `path` are not listed |
| `damaged[].files_total` | number | All uses found, also the ones not listed. A lower bound when `damaged_truncated` is true: the trees that the path pass did not walk are not counted |
| `damaged_truncated` | bool | True if a limit cut `damaged` or a `files` list, or stopped the path pass before the last tree |

When scrub finds damage or cannot run, it also writes one line
`{"error":"<text>"}` to stderr. The line is valid JSON. The quotes,
backslashes and newlines in the text are escaped.

## Exit status

```text
Exit status:
  0    the store is clean
  1    damage found: a bad object, or a metadata node that cannot be read
  2    scrub could not run: no store, a refused header, a hold that is
       lost, or no temp folder below <store>/local
  101  an internal error (a panic); Rust prints the cause
```

## What to do after damage

1. Mount the store. For each `live:` path in the report, delete the file.
   Then copy the file back from a backup. Do not write over the file in
   place. A write to a part of the file can read the bad chunk.
   For each `ref` path, the file is in the tree of that ref:
   - A branch: mount it with `slicefs mount <mountpoint> --store <store>
     --root <ref>`. Then delete the file and copy it back as above.
   - A tag or a pin: its mount is read-only. Thus you cannot delete the file.
     If you do not need the state of the ref, delete the ref with
     `slicefs root delete <store> <ref>`. See [Branches, tags and
     pins](roots.md).
2. Unmount the store. Run `slicefs scrub <store>` again. Then run `slicefs gc
   <store>`. A GC round can then delete the bad record.

GC removes a bad object only when no file and no ref uses it:

- GC keeps a bad object while a file or a ref uses it. To find the live
  objects, GC reads the metadata nodes, but not the chunk data. Thus it does
  not see that a chunk is bad.
- GC can copy the live objects of a pack to a new pack. It checks the hash of
  each object that it copies. If an object does not match its ID, GC does not
  copy it, and the pack stays. Thus GC does not copy a bad record, and scrub
  still finds the damage.
- When you delete the files that use a bad chunk, no live commit uses the
  chunk. Scrub then does not report it. A later GC round deletes the bad
  record when it deletes or rewrites the pack of the record.
- GC can fail to read a metadata node of a live tag or branch head, for
  example a node of the chunk list of a file. Then GC stops and deletes
  nothing. The error is `object <id> of a live tag or branch cannot be read;
  nothing is deleted until it reads again or its name is deleted`. Delete the
  listed files, or the ref that holds them, first. Then run GC again.
- GC exits with status 1 when a pack does not read or a live object has no
  pack.

Metadata:

- An `unreadable metadata` entry with `(listing incomplete below here)`
  tells you that the files below that path are not listed. They can also be
  damaged. Restore all of them from a backup.
