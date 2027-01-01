# Check a store with scrub

`slicefs scrub` checks the objects reachable from the live root and current
refs and lists the files that a bad object damages. It does not scan every
physical pack, unreferenced object or redundant copy. A clean result means
no damage was found in the checked roots; it is not a full-media check.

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
   one time for each commit while the node-ID working set holds it. It sorts
   the chunk IDs in temp files. Then it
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

Scrub does not change the data of the store, and it does not repair damage.
On a store that this release can write, scrub writes one record for each bad
copy that it finds. The records are in the folder `badcopy/` of the store
(#719). A copy is one stored instance of an object in one pack. When another
pack has a good copy of the same object, the read uses the good copy, and the
report does not show the object. Scrub still writes the record of the bad
copy. A hold is a lease record in the store.
When the store header has a node id and this machine has a boot id, the
hold also has a lock file `lease+<id>.lock` in the journal folder of this
machine. Scrub removes the record and the file at the end. Its sorter can write temp files below
`<store>/local/scratch/scrub` (for an S3 store, below the folder of the store
in `--local-dir`). Scrub removes these files at the end.

## When to run it

- After a crash or a power loss.
- After a disk error, for example an I/O error in the system log.
- Before you remove a backup of the files in the store; separately verify
  the files and the coverage of their retained refs. Scrub is not a backup.
- From time to time. A bad disk sector can stay hidden until a program
  reads it.

## Run time and memory

- The check pass reads the required objects of each distinct commit. In our historical test, scrub read at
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
- Scrub keeps maps that grow with the number of refs, distinct commits and
  distinct trees. The object-ID working sets have separate bounds: scrub keeps at most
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

A store with no damage found in the checked roots:

```text
SliceFS Scrub Report
====================
Roots verified   : 1
Corrupted roots  : 0
Status           : clean
Mounted          : no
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
Objects verified : 41
Bad objects      : 1

Damaged objects
---------------
1e878cf493ba24e7ae  damaged: damaged data: object 1e878cf493ba24e7aeb7dfb545963ba085600f035934d4f0752a91369562e5f91a in pack 1eddc085c9e8d4c9c68b38911f8158095626ab2fe747492ea3d13bc9d6fa7ea96e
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
Objects verified : 37
Bad objects      : 1

Damaged objects
---------------
1ea022fa6f397794d0  damaged: damaged data: object 1ea022fa6f397794d08e838a67ac7c4ee4d518c8907ce6e1229d1c993ff86a350a in pack 1e493ac94fe44606e2412b10a3f4c6b41a22e4ea779831dda5a2955e997aa79608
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
  0    no damage found in the checked roots
  1    damage found: a bad object, or a metadata node that cannot be read
  2    scrub could not run: no store, a refused header, a hold that is
       lost, or no temp folder below <store>/local
  101  an internal error (a panic); Rust prints the cause
```

## What to do after damage

Damage is in one stored copy of an object. The ID of the object does not change. When the store gets a good copy of the same bytes, each file, tag and pin that uses the object reads the good copy ([#719](https://github.com/o2alexanderfedin/slicefs/issues/719)).

A mount reads the records of bad copies when it starts. When you copy a file back from a backup, SliceFS does not use a bad copy that has a record. It stores the bytes again.

1. **Run scrub first, and keep the report.** Save the output of `slicefs scrub <store>`. The report shows each path that uses a bad object. Scrub also writes the records of the bad copies.
2. **Copy each file back.** Mount the store. For each `live:` path, delete the file and copy it from the backup. For a `ref` path in a branch, mount that branch with `slicefs mount <mountpoint> --store <store> --root <ref>`, and do the same steps. Then unmount.
   - A tag or a pin is read-only. You do not have to change it. When one file in a branch has the same bytes again, a read of the tag or the pin also gets the good bytes.
3. **Compare the files and run scrub again.** Mount the store. Compare each file with the backup, for example with `cmp <backup> <mountpoint>/<path>`. Then run `slicefs scrub <store>`. Remove the backup only when the files are equal and scrub is clean.

Notes:

- Do step 1 before step 2. If there is no record, a copy of the same bytes can use the bad copy again. If a read of the damaged file fails in the same mount, that mount also knows about the bad copy.
- Use a mount of this release or of a later release. Releases v2.6.0 and v2.7.0 do not read the records.
- The bad copy stays in its pack. GC deletes the bad copy only when the normal rules remove its pack. GC removes the record when the pack is gone.

Another method: make a new store from the backup. Use `slicefs store create`, `slicefs seed <new store> <backup folder> --name <tag>` and `slicefs root clone <new store> <tag> --name <branch>`. A new store has none of the old objects. It has only the files of the backup.

What we tested: SliceFS on Linux (FUSE in Docker), a directory store, a damaged chunk and a damaged metadata node (the chunk list of a file). Scrub ran first. Then the mount deleted the file and copied it back, with no read before. After two new mounts, the file was equal to the backup, and then scrub and GC gave exit status 0. The same steps also worked when a failed read in the mount was used in place of scrub. See [#719](https://github.com/o2alexanderfedin/slicefs/issues/719). We did not test a pin, a branch mount with `--root`, an S3 store or macOS.

### How GC treats a bad copy

- GC keeps a bad object while a file or a ref uses it. To find the live objects, GC reads the metadata nodes, but not the chunk data. Thus GC does not see that a chunk is bad.
- An object can have two copies. Before GC deletes one copy, it reads the copy that stays and checks its hash. If that copy is bad, GC keeps the other copy. GC never keeps only the bad copy of an object.
- GC can copy the live objects of a pack to a new pack. It checks the hash of each object that it copies. If an object does not match its ID, GC does not copy it, and the pack stays.
- GC does not delete a copy only because the copy is bad. The bad copy goes when the normal rules remove its pack.
- If the store has no good copy of a metadata node of a live tag or branch head, GC can fail to read that node. Then GC stops and deletes nothing. The error is `object <id> of a live tag or branch cannot be read; nothing is deleted until it reads again or its name is deleted`. Copy the file back (step 2), or delete the ref that holds it. Then run GC again.
- GC exits with status 1 when a pack does not read or a live object has no pack.

Metadata:

- An `unreadable metadata` entry with `(listing incomplete below here)`
  tells you that the files below that path are not listed. They can also be
  damaged. Restore all of them from a backup, with the steps above.

### Advisory store-index integrity

Scrub also checks the format-11 store index: each object referenced by the
newest supported manifest (base runs and filters) and each listed delta. It
streams the object's bytes and compares their hash with its content-addressed
name, so corruption in an unused filter page or location page is found too.
The delta listing is paginated and a snapshot is streamed, not held whole in
memory. A newer manifest version is not interpreted by this check. If GC
retires a key while scrub reads its object, the read failure is not reported
as damage to an active index.

Index findings appear in the existing `errors` list (and make the exit status
1); they do not imply that any file or user-data object is damaged. A failure
to verify because of backend I/O should be investigated and scrub retried.
For a damaged or missing named index object, run:

```sh
slicefs gc --rebuild-index STORE
slicefs scrub STORE
```

The explicit rebuild requests a new base even if ordinary GC's coverage
check passes. It uses the normal collector protocol and can rebuild in each
physical GC round of this repair command; `--for` cannot be combined with it.
An unsupported newer index, an exhausted build number or a busy collector
can prevent the requested rebuild. Check the command's report before
retrying scrub. A rebuild is not a repair of damaged user-data packs.
