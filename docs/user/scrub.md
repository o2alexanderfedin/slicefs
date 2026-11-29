# Check a store with scrub

`slicefs scrub` checks every stored object and lists the files that a bad
object damages.

## What scrub does

Scrub has two passes.

1. **The check pass.** Scrub reads each object of the live root and of each
   snapshot one time. It checks the CRC of the record and the hash of the
   data.
2. **The path pass.** This pass runs only when the check pass finds damage.
   Scrub walks the directories of the live root, then of each snapshot in
   version order. It prints the paths of the files that use each bad
   object.

Scrub opens the store for reading only. It does not change the store, and
it does not repair damage. Its sorters can write temp files below
`<store>/gc-tmp`. Scrub removes these files at the end.

## When to run it

- After a crash or a power loss.
- After a disk error, for example an I/O error in the system log.
- Before you remove a backup of the files in the store.
- From time to time. A bad disk sector can stay hidden until a program
  reads it.

## Run time and memory

- Scrub reads every stored object one time. In our test it read
  33.7 MB/s (a store of 205.6 MiB with 300,000 small files) and
  37.5 MB/s (a store of 16.4 MiB with 30,000 small files). See the section
  "Scrub (#210)" of [the memory research](../research/gc-memory.md).
- The path pass runs only after scrub finds damage. It reads every manifest
  again, for the live root and for each snapshot, but no chunk data. It
  also reads the extended attributes of each file. In the same test, a
  scrub that found damage took about twice as long as a clean scrub.
- The memory of the scrub walk does not grow with the store. In the test,
  the process used 22 MiB (30,000 files) and 37 to 55 MiB (300,000 files).
  Most of it is the open of the store: the index of one data pack. This
  part grows with the objects of one pack, up to the size limit of a pack.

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

You can run scrub on a mounted store. Then it prints this warning:

```text
Warning: Store is mounted; scrubbing closed segments only. Active writes not covered.
```

Writes that are not committed yet are not checked. For a full check,
unmount the store first.

## The output

A clean store:

```text
SliceFS Scrub Report
====================
Roots verified   : 2
Corrupted roots  : 0
Status           : clean
Mounted          : no
Saturated blocks : 0
Objects verified : 42
Bad objects      : 0
```

A store with one bad chunk. The file `/d00000/f5` uses it in the live root
and in snapshot 1:

```text
SliceFS Scrub Report
====================
Roots verified   : 2
Corrupted roots  : 2
Status           : damaged
Mounted          : no
Saturated blocks : 0
Objects verified : 41
Bad objects      : 1

Damaged objects
---------------
1e5ce74d0ddf315f4c  damaged: damaged data: object ObjectId(1e:5ce74d0ddf315f4c)
  live: /d00000/f5
  snapshot 1: /d00000/f5
```

Then scrub writes `slicefs scrub error: scrub found damage: N bad
object(s), M error(s)` to stderr.

Each line below a bad object is one use of it:

- `live: <path>` is a file of the live root.
- `snapshot <version>: <path>` is a file of that snapshot.
- ` (xattr <name>)` at the end: the value of that extended attribute uses
  the object, not the file content.
- ` (listing incomplete below here)` at the end: scrub cannot read that
  directory, so the files below it are not listed.
- `metadata` in place of the object ID: a metadata node that scrub cannot
  read. The line below it gives the path where the walk stopped.
- Each name of a hard-linked file is its own line.
- `(N more files not listed)`: there are more uses than the report keeps.

### JSON fields

With `--json`, scrub prints one JSON object to stdout.

| Field | Type | Meaning |
|---|---|---|
| `roots_verified` | number | The roots read: the live root and each snapshot |
| `corrupted_roots` | number | The roots with at least one find |
| `status` | string | `clean` or `damaged` |
| `mounted` | bool | True if the store was mounted |
| `errors` | list of strings | Other errors; at most 1,000 lines, then one line with the count not listed |
| `saturated_blocks` | number | Blocks with a saturated refcount; GC never removes them |
| `objects_verified` | number | The objects read with no error |
| `bad_objects` | number | All bad objects found, also the ones not listed |
| `damaged` | list | The bad objects (at most 10,000), then the metadata entries (at most 1,000) |
| `damaged[].object` | string or null | The full object ID in hex; `null` for `unreadable metadata` |
| `damaged[].error` | string | `missing`, `damaged`, `unknown hash`, `I/O` or `unreadable metadata` |
| `damaged[].detail` | string | The error text |
| `damaged[].files` | list | The uses of the object (at most 10,000 in the whole report) |
| `damaged[].files[].root` | string | `live` or `snapshot` |
| `damaged[].files[].version` | number or null | The snapshot version; `null` for `live` |
| `damaged[].files[].path` | string | The path from the root directory, starting with `/` |
| `damaged[].files[].xattr` | string | Only for an xattr value: the name of the xattr |
| `damaged[].files[].incomplete` | bool | Only when true: the files below `path` are not listed |
| `damaged[].files_total` | number | All uses found, also the ones not listed |
| `damaged_truncated` | bool | True if a limit cut `damaged` or a `files` list |

When scrub finds damage or cannot run, it also writes one line
`{"error":"<text>"}` to stderr. The line is valid JSON: quotes,
backslashes and newlines in the text are escaped.

## Exit status

```text
Exit status:
  0    the store is clean
  1    damage found: a bad object, or a metadata node that cannot be read
  2    scrub could not run: no store, a legacy store, a refused header,
       segments that do not load, or no temp folder in <store>/gc-tmp
  101  an internal error (a panic); Rust prints the cause
```

## What to do after damage

1. Mount the store. For each `live:` path in the report, delete the file.
   Then copy the file back from a backup. Do not write over the file in
   place: a write to a part of the file can read the bad chunk.
2. Unmount the store. For each `snapshot <version>:` path in the report,
   delete that snapshot: `slicefs snapshot delete <store> <version>`. Do
   not restore files from such a snapshot.
3. Run `slicefs gc <store>`.
4. Run `slicefs scrub <store>` again.

GC removes a bad object only when no file and no snapshot uses it:

- GC keeps a bad object while a file or a snapshot uses it. The GC does not
  read the chunk data, so it does not see that the chunk is bad.
- GC can copy the bad record to a new pack. It copies the record unchanged,
  so scrub still finds the damage.
- In our test, `slicefs gc` and `slicefs gc --full` exited 0 on a store
  with a bad chunk. Scrub found the same bad object and the same path
  after each GC. After the files and the snapshot that used the chunk were
  deleted, a GC removed it, and scrub exited 0
  (`scripts/docker-linux-test/run.sh snapshot-delete`).
- If the bad object is a node of a file's chunk list, GC cannot read it.
  Then GC stops with an error (`GC mark: object ...`) and deletes nothing.
  Delete the listed files first, then run GC again. GC also reads the
  snapshots, so if a snapshot uses that file, GC stops until the snapshot
  is deleted.

Metadata:

- An `unreadable metadata` entry with `(listing incomplete below here)`
  means that the files below that path are not listed. They can be damaged
  too. Restore all of them from a backup.
