# Check a store with scrub

`slicefs scrub` checks every stored object and lists the files that a bad
object damages.

## What scrub does

Scrub has two passes.

1. **The check pass.** Scrub reads each object of the live root and of
   every ref (the commit that the ref names and the files of its tree) one
   time. It checks the CRC of the record and the hash of the data. A parent
   commit that a GC removed is not damage: scrub does not read parent
   commits, so it does not report a missing parent.
2. **The path pass.** This pass runs only when the check pass finds damage.
   Scrub walks the directories of the tree of the live root, then of the
   tree of each ref, in ID order. It walks each distinct tree one time: a
   ref whose tree is the tree of the live root or of an earlier ref adds no
   walk. It prints the paths of the files that use each bad object, and the
   root of each path. When the report holds 10,000 uses, scrub does not walk
   the trees that are left, and the report says that the list is cut.

Before the two passes, scrub reads the root node of each distinct tree: the
tree of the live root and the tree of each ref. The line `Roots verified`
gives the count.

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
  again, for the live root and for each distinct tree of the refs, but no
  chunk data. It also reads the extended attributes of each file. In our
  tests, a scrub that found damage took 2 to 3.6 times as long as a clean
  scrub.
- A store with many refs and damage takes one walk for each distinct tree.
  Refs on the same commit, or on commits with the same tree, add no walk.
- The memory of the scrub does not grow with the store. In the test, the
  process used 21 MiB (30,000 files) and 28 MiB (300,000 files) of
  anonymous memory. The index of a data pack is read in windows.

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
  live: /d00000/f5
```

A store with one bad chunk that only the tag `v1` holds. The live root does
not have the file `/big.bin`, the tree of the tag has it:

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
  ref 018bcf (v1): /big.bin
```

Then scrub writes `slicefs scrub error: scrub found damage: N bad
object(s), M error(s)` to stderr.

Each line below a bad object is one use of it:

- `live: <path>` is a file of the live root.
- `ref <short ID> (<name>): <path>` is a file of the tree of a ref.
  `<short ID>` is the shortest unique prefix of the ref ID, as `root list`
  shows it. A ref with no name has no ` (<name>)` part. When the live root
  and a ref, or two refs, have the same tree, scrub walks the tree one time:
  the line names the live root, or else the first of the refs in ID order.
- ` (xattr <name>)` at the end: the value of that extended attribute uses
  the object, not the file content.
- ` (listing incomplete below here)` at the end: scrub cannot read that
  directory, so the files below it are not listed.
- `metadata` in place of the object ID: a metadata node that scrub cannot
  read. The line below it gives the path where the walk stopped.
- Each name of a hard-linked file is its own line.
- `(N more files not listed)`: there are more uses than the report keeps.
  When the report is cut (`The list is cut: ...`), scrub can stop the walk
  of the trees early, so N counts only the uses in the trees that it
  walked: there can be more.

### JSON fields

With `--json`, scrub prints one JSON object to stdout.

| Field | Type | Meaning |
|---|---|---|
| `roots_verified` | number | The root nodes read with no error: the tree of the live root and each distinct tree of the refs |
| `corrupted_roots` | number | The roots (the tree of the live root and each distinct tree of the refs) with at least one find. A lower bound when `damaged_truncated` is true: the trees that the path pass did not walk are not counted |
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
| `damaged[].files[].root` | string | `live` (the tree of the live root) or `ref` (the tree of a ref) |
| `damaged[].files[].ref` | string | Only for `ref`: the full ref ID, as `root list --json` prints it in `id` |
| `damaged[].files[].version` | null | Always `null` |
| `damaged[].files[].path` | string | The path from the root directory, starting with `/` |
| `damaged[].files[].xattr` | string | Only for an xattr value: the name of the xattr |
| `damaged[].files[].incomplete` | bool | Only when true: the files below `path` are not listed |
| `damaged[].files_total` | number | All uses found, also the ones not listed. A lower bound when `damaged_truncated` is true: the trees that the path pass did not walk are not counted |
| `damaged_truncated` | bool | True if a limit cut `damaged` or a `files` list, or stopped the path pass before the last tree |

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
   For each `ref` path, the file is in the tree of that ref:
   - A branch: mount it with `slicefs mount <mountpoint> --store <store>
     --root <ref>`, then delete the file and copy it back as above.
   - A tag or a pin: its mount is read-only, so you cannot delete the file.
     If you do not need the state of the ref, delete the ref with
     `slicefs root delete <store> <ref>`. See [Branches, tags and
     pins](roots.md).
2. Unmount the store. Run `slicefs scrub <store>` again. (Object
   collection is off for now: `slicefs gc` deletes no object, so it does not
   remove a bad object.)

GC removes a bad object only when no file and no ref uses it:

- GC keeps a bad object while a file or a ref uses it. The GC does not
  read the chunk data, so it does not see that the chunk is bad.
- GC can copy the bad record to a new pack. It copies the record unchanged,
  so scrub still finds the damage.
- In our test, `slicefs gc` and `slicefs gc --full` exited 0 on a store
  with a bad chunk. Scrub found the same bad object and the same path
  after each GC. After the files that used the chunk were deleted, a GC
  removed it, and scrub exited 0.
- If the bad object is a node of a file's chunk list, GC cannot read it.
  Then GC stops with an error (`GC mark: object ...`) and deletes nothing.
  Delete the listed files first, then run GC again.

Metadata:

- An `unreadable metadata` entry with `(listing incomplete below here)`
  means that the files below that path are not listed. They can be damaged
  too. Restore all of them from a backup.
