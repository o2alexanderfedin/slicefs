# Store header and format policy

This page gives the store header, the feature flags, the messages and the
format policy of a SliceFS store. It also gives the bytes of the metadata
maps and of the commit object. The format is not frozen yet: it can still
change before a freeze, which is a later decision.

The code of the header is `crates/slicefs/src/header.rs`.

## Store format 10

The store format of this build is 10 (`FORMAT_NUMBER`). Every object of
the store is an object of the engine.

- A store in a directory has the folders of the engine (`STORE_DIRS` in
  `crates/slicefs/src/backend/dir.rs`): `pack/`, `name/`, `lease/`, `gc/`,
  `branch/`, `moved/` and `temp/`, and `local/` for the files of this
  machine. The engine also makes one lock file `lock-<space>` for each
  space in the store directory (`crates/storage/src/shared_dir.rs`).
- `local/` is the default journal folder (`--local-dir`): it holds the
  write log of each branch on this machine.
- `ctl/` is the request spool of a mount (see "The request spool").
- A store `s3://BUCKET/PREFIX` has no directory. Its journal folder, its
  `ctl/` folder and the file of its store lock are in the folder of the
  store in `--local-dir`.
- The first line of the header is `slicefs-store 10 ...`. Every format 10
  header has the incompat flags `refs` and `engine` (`ENGINE_FLAG`, release
  word `ENGINE_RELEASE`, now `v2.5`). A header with no `engine` flag, or
  with another class for it, is refused (M9).
- A store of an older format is refused at every open, and nothing in it
  changes. A header object with a format number below 10 gets M2. A
  directory with a `FORMAT` file (the header file of an older SliceFS) gets
  M21, with the number in the first line of that file. No migration tool
  exists.
- The header keeps the lines `hash <name>` and `chunks <min> <avg> <max>`.
  Every open gives both to the engine front (`chunk_store::Options`).
- A store has one hash and one chunk profile for all its life. `--hash` with
  another hash than the store has is refused (M22). `--chunk-profile` with
  another profile is refused (M16). `slicefs rehash` writes a copy of the
  store with another hash or chunk profile. The max chunk of a profile is at
  most 16 MiB.
- `--compression` sets the zstd level of the new data of a mount. The
  default is `zstd:3` (`DEFAULT_COMPRESSION`). The engine has no "no
  compression": `none` gives level 0, and level 0 is the default level of
  zstd (3). A command that sets no level writes with level 3
  (`DEFAULT_ZSTD_LEVEL`). `--cache-size` is accepted and has no effect.

## Header object

- The header is one engine object of kind `K_FORMAT` (10). The create-once
  tag `sys/format` (`FORMAT_TAG`) names it. There is no `FORMAT` file.
- The ID of the object is made with the hash of the store, so the first
  byte of the ID (the tag byte) names the hash. An open reads the tag first.
  It sets the hash of the engine store from that byte, and only then reads
  the object. A tag of another kind, or a tag byte that names no hash that
  this SliceFS knows, is refused (M24).
- The `hash` line of the text must name the hash of the ID (M23). No hash
  line means `blake3-256`.
- The header is text, one item on each line, and each line ends with `\n`.
  It is at most 64 KiB (`MAX_HEADER`); a larger object is refused (M10). An
  object that is not UTF-8 text is refused (M12).
- The tag is made one time, so the header of a store never changes. A second
  create looks at the tag first and changes nothing (M20). A create that
  loses a race to a parallel create gets `NameTaken` from the engine, and
  changes nothing too.
- The header is the first write of a new store: no tree is written before
  it. The engine open of that write makes the store directory and the
  directories above it.
- A read of a directory with no `name/` finds no header and makes nothing
  there.
- A store with a tag or a branch but no header is refused (M1). Packs alone
  are no data: a crash between the write of the header object and the
  publish of its tag leaves such a pack, and the store is still new.

Every new header has these lines, in this order:

1. the first line;
2. `node <id>`: the node ID of the store, 16 random bytes from
   `/dev/urandom`, made with the header. Every commit object of the store
   carries it;
3. `incompat refs v2.5` and `incompat engine v2.5`;
4. `hash <name>`, and for `sha256` the flag line
   `incompat hash-sha256 v2.3` right after it;
5. for a chunk profile that is not 4/8/32 KiB: `chunks <min> <avg> <max>`
   and `ro_compat chunk-profile v2.3`;
6. for a boundary salt: `boundary-salt <salt>` and
   `ro_compat boundary-salt v2.4`;
7. for the new store of `slicefs rehash`: `rehash-of <id>`, the node ID of
   the source store.

`seed` makes a new store. These options set its header:

- `seed --hash sha256` gives the hash line `sha256`.
- `seed --chunk-profile MIN/AVG/MAX` (sizes in KiB) gives the profile.
- `seed --boundary-salt random` (32 bytes from `/dev/urandom`) or
  `seed --boundary-salt <64 hex digits>` gives the salt.

The hidden option `--format-line` adds lines at the end of the header, for the tests of
unknown flags. The whole text is parsed before the write, so a bad line
makes no store. The flags of these lines do not refuse the `seed` that makes
the store.

`seed` into a store that has a header and a branch is refused, and nothing
changes. Another salt (M18) or another profile (M16) is refused first, then
a header that this build may not write (M1, M5, M6w), then the store itself
(M20). A store that has the header and no branch is a `seed` that a crash
stopped: the `seed` goes on.

The header of a new store (`seed --branch host-a`; the node ID is a sample
value):

```
slicefs-store 10 (engine store: header with feature flags, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash blake3-256
```

The header of a new store with the chunk profile 16/64/256 KiB
(`seed --chunk-profile 16/64/256`; the release word is the value of
`CHUNK_PROFILE_RELEASE`):

```
slicefs-store 10 (engine store: header with feature flags, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash blake3-256
chunks 16384 65536 262144
ro_compat chunk-profile v2.3
```

The header of a new store with the hash SHA-256 (`seed --hash sha256`; the
release word is the value of `HASH_SHA256_RELEASE`):

```
slicefs-store 10 (engine store: header with feature flags, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash sha256
incompat hash-sha256 v2.3
```

The header of a new store with a boundary salt (`seed --boundary-salt` with
a sample value; the release word is the value of `BOUNDARY_SALT_RELEASE`):

```
slicefs-store 10 (engine store: header with feature flags, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash blake3-256
boundary-salt 00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff
ro_compat boundary-salt v2.4
```

The salt is an optional key of the boundary hash of the metadata trees (see
"Boundary salt"). The default is no salt, so equal metadata gives equal tree
nodes in every store. The salt is fixed when the store is made: SliceFS has
no command to change it, and an existing store refuses any other salt (M18).
The salt is not a secret: it is plain text in the header.

A header with one unknown flag of each class (three `--format-line`
options; the names and the release `r-test` are samples):

```
slicefs-store 10 (engine store: header with feature flags, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash blake3-256
compat example-feature r-test
ro_compat example-read-feature r-test
incompat example-new-feature r-test
```

## Grammar and parse order

Lines are split into words at each space.

| Line | Form | Rules |
|------|------|-------|
| First line | `slicefs-store <number> [free text]` | `<number>` is decimal digits. The free text is optional and SliceFS does not read it. |
| Flag line | `<class> <name> <release>` | Exactly three words. `<class>` is `compat`, `ro_compat` or `incompat`. |
| Node line | `node <id>` | The random ID of the store. Exactly two words. `<id>` is exactly 32 digits of `0-9` and `a-f` (lowercase) and stands for 16 bytes. At most one node line. It always comes with the incompat flag `refs`, and the flag always comes with the line. A format 10 header has the line. Any other line that starts with the word `node` is an error (M9). |
| Hash line | `hash <name>` | Exactly two words. At most one hash line. No hash line means `blake3-256`. |
| Chunks line | `chunks <min> <avg> <max>` | The FastCDC chunk profile of the store. Exactly four words. The sizes are in bytes, as decimal digits. They are powers of two with min < avg < max, max at most 16 MiB (16777216), and at least the FastCDC minimums (min 64 B, avg 256 B, max 1 KiB). FastCDC must cut a run of zeros at max. At most one chunks line. It always comes with the ro_compat flag `chunk-profile`, and the flag always comes with the line. No chunks line means 4/8/32 KiB. |
| Boundary-salt line | `boundary-salt <salt>` | The key of the boundary hash of the metadata trees. Exactly two words. `<salt>` is exactly 64 digits of `0-9` and `a-f` (lowercase) and stands for 32 bytes. At most one salt line. It always comes with the ro_compat flag `boundary-salt`, and the flag always comes with the line. No salt line means no salt. Any other line that starts with the word `boundary-salt` is an error (M9). |
| Rehash-of line | `rehash-of <id>` | The node ID of the source store of a rehash copy. Exactly two words, with an `<id>` as in the node line. At most one. Any other line that starts with the word `rehash-of` is an error (M9). |
| Other line | any other text | An unknown setting (see the parse order). |

- `<name>`: 1 to 64 characters; lowercase letters `a-z`, digits `0-9` and
  `-`; it starts and ends with a letter or a digit; no `--` (kebab-case).
  A flag name occurs at most once in the header.
- `<release>`: 1 to 32 printable ASCII characters, with no space. It is the
  first SliceFS release that knows the flag. SliceFS shows it in messages
  and in `stats`. SliceFS never compares it.
- A `hash` line that does not have exactly two words is an other line.
- The node, hash, chunks, boundary-salt and rehash-of lines are store
  settings, not flags. A hash name that this SliceFS does not know is
  refused.

Parse order:

1. Read the number of the first line. If the first line does not have the
   form `slicefs-store <number>`, stop (M4). If the number is below 10,
   stop (M2). If it is above 10, stop (M3). A store of another number can
   have another header layout, so SliceFS reads no more lines.
2. Read all other lines in their order. A bad flag line, a flag name that
   occurs two times, two hash lines, and a bad or second node, rehash-of,
   chunks or boundary-salt line stop the parse (M9). These errors occur also
   when a flag is unknown.
3. Check the pairs, in this order (each failure is M9):
   - a chunks line with no `chunk-profile` flag, a `chunk-profile` flag
     with no chunks line, or a `chunk-profile` flag that is not ro_compat;
   - the same three rules for the boundary-salt line and the flag
     `boundary-salt`;
   - a node line with no `refs` flag, a `refs` flag with no node line, a
     `refs` flag that is not incompat, or a header with neither;
   - no `engine` flag, or an `engine` flag that is not incompat;
   - a `hash sha256` line with no `hash-sha256` flag, or a `hash-sha256`
     flag that is not incompat. A `hash-sha256` flag with no `hash sha256`
     line is valid.
4. A rehash copy that is not done (a `rehash-of` line and no tag
   `sys/rehash-done`) is refused at every open (M25).
5. Find the unknown flags: the flags whose name is not in `KNOWN_FLAGS`.
   The strongest unknown flag decides:
   - an unknown incompat flag: refuse (M5);
   - else an unknown ro_compat flag: read-only;
   - else an unknown compat flag: go on, read and write.
   When a flag is unknown, other lines are allowed: they belong to the
   unknown feature.
6. If no flag is unknown, an other line is an error (M9, `unknown setting`).

Rule for later releases: a new setting line always comes with a flag. Thus
an older SliceFS never finds an unknown line without an unknown flag.

## Flag classes

What a SliceFS does when the header has a flag that it does not know (a
known flag changes nothing in this table):

| Class | Decision | Commands that write (seed, gc, rehash, a ref command that writes) | Commands that read (stats, scrub) | mount |
|-------|----------|-------------------------------------------------------------------|------------------------------------|-------|
| compat | go on | run | run | read-write mount |
| ro_compat | read-only | refused (M6w) | run | read-only mount (M6), see the read-only mode |
| incompat | refuse | refused (M5) | refused (M5) | refused (M5) |

A SliceFS that knows the flag (the name is in its `KNOWN_FLAGS`) opens the
store for read and write. `rehash` reads its source, but the source must be
a store that this build can write: its unknown flags would be lost in the
copy.

If the header has more than one unknown incompat flag, the message has one
M5 text for each of them. If it has more than one unknown ro_compat flag,
the messages name the first of them in the header.

## Flag list

Store format 10 has five flags: `KNOWN_FLAGS` is `chunk-profile`,
`hash-sha256`, `boundary-salt`, `refs` and `engine`.

| Name | Class | Release | What it means |
|------|-------|---------|---------------|
| chunk-profile | ro_compat | `CHUNK_PROFILE_RELEASE` | The store has a FastCDC chunk profile that is not 4/8/32 KiB, in its `chunks` line. A build that does not know the flag can read the store, but it would write it with another profile. |
| hash-sha256 | incompat | `HASH_SHA256_RELEASE` | The store has objects with SHA-256 IDs (tag 0x12). A build that does not know the flag cannot verify these objects, so it must not open the store. SliceFS writes the flag in the first header of a store with the hash `sha256`: the store of `seed --hash sha256` and the copy of `rehash --to sha256`. |
| boundary-salt | ro_compat | `BOUNDARY_SALT_RELEASE` | The store has a boundary salt, in its `boundary-salt` line. A build that does not know the flag can read the metadata trees, because a reader follows the node keys and does not cut. It must not write them: it would cut them with another rule (no salt). |
| refs | incompat | `REFS_RELEASE` | The store has refs (branches, tags and pins) and commit objects that carry the node ID of the store, in its `node` line. A build that does not know refs would not see them, and its collector would free what they keep alive, so it must not open the store. Every new header has the flag. |
| engine | incompat | `ENGINE_RELEASE` | The store keeps its objects in the engine spaces (`pack/`, `name/`, `branch/` and the others), not in the pack files of older formats. A build that does not know the flag must not open the store. Every format 10 header has the flag. |

The release words are constants in `header.rs`. `CHUNK_PROFILE_RELEASE` and
`HASH_SHA256_RELEASE` are `v2.3`, `BOUNDARY_SALT_RELEASE` is `v2.4`, and
`REFS_RELEASE` and `ENGINE_RELEASE` are `v2.5`.

Rule to add a flag:

1. Choose the class by what a build that does not know the flag can do
   safely with a store that uses the feature:
   - it can read and write the store: `compat`;
   - it can only read the store: `ro_compat`;
   - it cannot read the store: `incompat`.
2. Choose a short kebab-case name (see the grammar).
3. The release is the first release that knows the flag.
4. Add the name to `KNOWN_FLAGS` in `header.rs`.
5. Write the flag line in the first header of a store that uses the
   feature. A header is never rewritten.
6. Add a row to the table above.

## Read-only mode

A mount of a store with an unknown ro_compat flag is read-only. The mount
does these steps in this order:

1. The header check of a mount.
2. `--chunk-profile` with another profile than the store has: refused (M16).
3. `--root`, or `--commit` with `--temp`: refused. These need a store that
   this release can write.
4. `--hash`: refused (M11).
5. `--follow-interval` with a value that is not 0: refused.
6. The store lock, shared (see "Store lock").
7. A reader of the head commit of the branch (`--branch`, default the branch
   of this host). The reader takes no hold and writes no lease record.
8. The write log of the branch on this machine: when it has requests that
   no commit covers, the mount is refused (M7). This release cannot replay
   them.
9. M6 on stdout, then the line `Chunk store: read-only.`

The mount then:

- has the FUSE `RO` option;
- makes no `ctl/` folder and starts no request thread;
- writes no write log, and starts no flusher, no commit timer, no collector
  thread and no expiry pass;
- does no commit at unmount.

Each request that changes the store gets `EROFS` from the daemon, beside the
kernel `RO` option. A backend may not honour `RO`, so the daemon does not
rely on it. The requests are `setxattr`, `removexattr`, `write`, `create`,
`mkdir`, `mknod`, `symlink`, `link`, `unlink`, `rmdir`, `rename` and
`setattr`. An `open` with a write access mode, or with `O_TRUNC`, gets
`EROFS` too. The check comes before the request changes anything or adds a
record to the write log. Reads work as before.

Commands that read: `stats`, `scrub`, and `mount` in this read-only mode.
Commands that write: `seed`, `gc`, `rehash`, and a ref command that writes.

Two other mounts of a store that this release can write are read-only too,
but they are not this mode:

- A mount of a tag or a pin (`--root`) is a reader of its commit with a
  hold, and it has the request thread.
- A mount with `--read-only` is a reader of the head commit of its branch
  with a hold. It has no lease, no journal and no `ctl/` folder.

Both write nothing to the store but the hold.

## Store lock

- The store lock is a `flock` of the store directory. A store
  `s3://BUCKET/PREFIX` has no directory: its lock is a `flock` of the file
  `store.lock` in the folder of the store in `--local-dir`. That lock is a
  lock of this machine for this store.
- It is the mark of a reader that holds nothing that the collector respects:
  a read-only mount of a store that this release can only read, and the
  source of `rehash`. Each takes it shared, with a short retry (250 ms), and
  holds it until it ends. Many readers hold it together.
- It fences no writer. A writer (a mount, `seed`, a command that commits)
  holds the lease of its branch, and a reader of a tag or a pin has a hold.
  The engine collector respects both.
- `slicefs gc` and the collector thread of a mount (`--gc-interval`) look
  for this mark before a round (`refuse_beside_readers`): they take the lock
  exclusive and drop it at once. When a reader holds it, `gc` is refused
  (M27), and the collector thread runs no round and says so once.
- `stats` and `scrub` show `Mounted` as `yes` when a reader holds the lock.
- `rehash` takes no lock of the new store: the copy holds the lease of the
  branch of the new store, so a second run into the same new store stops
  with the busy text of the lease and changes no file.
- A `flock` belongs to the open handle, and a child process that another
  thread of the process starts keeps a copy of each open handle until its
  exec ends (on a busy host a spawn took up to 2 s). So each holder unlocks
  the lock before it closes the handle (`header::Flock`). A close alone
  leaves the lock to that copy, and the next take is refused.
- On a file system with no `flock`, there is no lock, and the commands run
  as with no reader.

### Rehash copy

- The new store of `rehash` has the line
  `rehash-of <node ID of the source>` in its header, from its first write. Until the create-once tag
  `sys/rehash-done` exists, every open of it is refused (M25). `rehash`
  makes that tag last.
- `rehash` keeps its temp files in the folder `rehash-tmp` of the new store
  directory (for a store `s3://BUCKET/PREFIX`: in the folder of the store in
  `--local-dir`). It removes the folder at its end, and also on an error
  that is not a crash. The map of `rehash --dry-run` goes to a new folder in
  the system temp dir (`TMPDIR`), not to the store.

## The request spool

`ctl/` is the request spool of a mount (`crates/slicefs/src/ctl.rs`). Only
`root commit` asks a live mount through it; the other ref commands need no
mount. The folder is `ctl` in the store directory, and for a store
`s3://BUCKET/PREFIX` it is `ctl` in the folder of the store in
`--local-dir`.

- A writable mount, and a mount of a tag or a pin of a store that this
  release can write, make `ctl/` with mode 0700, or set that mode. A `ctl`
  that is not a directory, or whose owner is not the user of the mount,
  refuses the mount.
- The mount refuses to start when a live mount of the store holds
  `ctl/mounted.lock`. Then it removes every file in `ctl/` except the
  regular files `server.lock` and `mounted.lock`, and takes both locks
  exclusive. The open of a lock file follows no symlink.
- `ctl/mounted.lock` is held from the start of the mount to the end of its
  stop. It fences no writer. It tells `unmount` and `stats` that a mount of
  this store runs on this machine.
- `ctl/server.lock`: the request thread holds an exclusive `flock` on it for
  its whole life. A client tests it with one shared take and no retry, and
  never makes the file.
- A request is one file, named by a UUIDv7. The client writes `<id>.req.tmp`
  and renames it to `<id>.req`. The server renames `<id>.req` to
  `<id>.running` (the claim), runs the request, writes `<id>.res.tmp` (mode
  0600, made new, so a symlink is not followed), renames it to `<id>.res`,
  and removes `<id>.running`. The client reads `<id>.res` and removes it.
- A request and a reply are JSON with `schema` 1. The server reads at most
  1 MiB of a request (`MAX_BODY`). No request file and no reply file is
  synced: they are not durable state.
- A mount of a store that this release can only read, and a mount with
  `--read-only`, make no `ctl/`.
- On a file system with no `flock`, the server takes no lock, so no client
  sees it (see [docs/user/limits.md](../user/limits.md)).

## Messages

`{store}` is the store path as given on the command line. The texts of M9,
M10 and M12 name `{store}/FORMAT`: that is the header object.

| Id | When | Text |
|----|------|------|
| M1 | The store has a tag or a branch, but no header. | `{store} has data but no store header (the tag sys/format is missing). This SliceFS does not open a store with no header.` |
| M2 | The format number of the header is below 10. | `{store}: store format {n} is not supported: this SliceFS reads format {known}, and no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).` |
| M3 | The format number is above 10. | `{store} was made by a newer SliceFS (store format {n}). This SliceFS reads store format {known} only.` |
| M4 | The first line does not have the form slicefs-store and a number. Also the first line of a `FORMAT` file with no number. | `{store}: unknown store format {line:?}` |
| M5 | An unknown incompat flag, for any command. | `{store} uses the feature {name}, which needs SliceFS {release} or later. This SliceFS cannot open it.` |
| M6 | An unknown ro_compat flag: the mount is read-only (printed on stdout). | `Mounting read-only: {store} uses the feature {name}, which needs SliceFS {release} or later to write.` |
| M6w | An unknown ro_compat flag, for a command that writes. | `{store} uses the feature {name}, which needs SliceFS {release} or later to write. This SliceFS can only read it.` |
| M7 | A read-only mount, and the write log has requests to replay. | `{store} has {n} request(s) in its write log. They must be replayed, but this SliceFS can only mount the store read-only (feature {name} needs SliceFS {release} or later). Mount it once with SliceFS {release} or later.` |
| M9 | A line of the header is bad. | `{store}/FORMAT line {k}: {reason}: {line:?}` |
| M10 | The header object is larger than 64 KiB. | `{store}/FORMAT is larger than 64 KiB; it is not a SliceFS store header.` |
| M11 | A read-only mount with the option `--hash`. | `{store} can only be mounted read-only (feature {name} needs SliceFS {release} or later to write), so --hash cannot change its write hash.` |
| M12 | The header object is not UTF-8 text. | `{store}/FORMAT is not UTF-8 text; it is not a SliceFS store header.` |
| M16 | `seed` or `mount` with `--chunk-profile` that differs from the profile of the store (also a read-only mount). Nothing in the store changes. | `{store} has the chunk profile {have}; --chunk-profile {want} is another profile. The chunk profile of a store is fixed when the store is made.` |
| M18 | `seed` with `--boundary-salt` on an existing store whose salt differs (also a store with no salt, and always for `random`). Nothing in the store changes. | `{store} has {have}; --boundary-salt {want} is another salt. The boundary salt of a store is fixed when the store is made.` |
| M19 | A mount of a store whose root record fields are not prolly trees (a store of a development build with flat maps). Nothing in the store changes. | `{store} was made by a development build of SliceFS (flat metadata maps). This SliceFS reads store format 10 only, and no migration tool exists. Copy the files into a new store with the steps in docs/user/upgrade.md.` |
| M20 | `seed` into a store that has a header and a branch, and a create of a header when the tag is there. Nothing in the store changes. | `{store}: the store exists: sys/format is there. A store is made one time: use a new directory.` |
| M21 | A directory with a `FORMAT` file whose first line has a number. | `{store}: store format {n} in a FORMAT file is not supported: this SliceFS keeps the format in the store engine; no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).` |
| M22 | `--hash` with another hash than the store has (`seed`, `mount`). | `{store} has the hash {have}; --hash {want} is another hash. The hash of a store is fixed when the store is made: copy the store with` `slicefs rehash --to {want}`. |
| M23 | The `hash` line names another hash than the ID of the header object. | `{store}: the header says hash {line}, but its object id is made with {id}. The store is damaged or was edited.` |
| M24 | The tag `sys/format` names an object of another kind, or its ID has a tag byte of no known hash. | `{store}: the tag sys/format is not a store header: {what}` |
| M25 | An open of a rehash copy that is not done. | `the copy of rehash into {store} is not done: run the same slicefs rehash command again` |
| M26 | A reader cannot take the shared store lock. | `{store} is in use: a command that holds the store lock runs now. Run the command again when it ends.` |
| M27 | `gc` while a reader holds the store lock. | `{store} is in use: a read-only mount or a rehash reads it and holds nothing that the collector respects. Wait until it ends, then run gc again.` |
| M28 | The header is not there after its write. | `{store}: the tag sys/format is missing after its write` |
| M29 | `rehash` opens a copy whose header has no `rehash-of` line. | `{store} is not a copy that slicefs rehash writes (its header has no rehash-of line)` |
| M30 | A new header with a hash that this SliceFS does not know. | `the hash {name} is not a hash that this SliceFS knows` |

The values in the texts:

- `{name}` and `{release}`: the words of the flag line. `{name}` in M30: the
  name of the hash.
- `{n}` in M2, M3 and M21: the format number of the store. `{known}` in M2
  and M3: 10, the format number of this SliceFS. `{n}` in M7: the number of
  requests in the write log.
- `{have}` in M16: the profile of the store; `{want}`: the profile of the
  option. Each is printed as `<min>/<avg>/<max> KiB`, or in bytes with `B`
  when a size is not whole KiB.
- `{have}` in M18: `a boundary salt` or `no boundary salt`; `{want}`: the
  option as given (`random`, or the 64 hex digits).
- `{have}` and `{want}` in M22: the hash names. `{line}` in M23: the name in
  the `hash` line; `{id}`: the hash of the ID.
- `{what}` in M24: `its kind is {kind}, not 10`, or
  `the id tag byte {tag} names no hash that this SliceFS knows`.
- `{k}` in M9: the line number (the first line is 1). `{line:?}` in M4 and
  M9: the line, in double quotes.
- `{reason}` in M9 is one of:
  - `bad feature flag line`
  - `the feature {name} is listed twice`
  - `two hash lines`
  - `bad node line`
  - `two node lines`
  - `bad rehash-of line`
  - `two rehash-of lines`
  - `bad chunks line`
  - `two chunks lines`
  - `bad boundary-salt line`
  - `two boundary-salt lines`
  - `chunks line with no chunk-profile flag`
  - `chunk-profile flag with no chunks line`
  - `the feature chunk-profile must be ro_compat`
  - `boundary-salt line with no boundary-salt flag`
  - `boundary-salt flag with no boundary-salt line`
  - `the feature boundary-salt must be ro_compat`
  - `node line with no refs flag`
  - `refs flag with no node line`
  - `the feature refs must be incompat`
  - `a format 10 header needs a node line` (line 1)
  - `a format 10 header needs the engine flag` (line 1)
  - `the feature engine must be incompat`
  - `hash sha256 with no hash-sha256 flag`
  - `the feature hash-sha256 must be incompat`
  - `unknown setting`

Texts of other files:

- `gc`, `rehash`, `stats`, `scrub` or a ref command on a directory with none
  of the folders `pack/`, `name/` and `branch/` and no `FORMAT` file
  (`content.rs`; the command makes nothing there):
  `store not found at {store}: no pack/, name/ or branch/ directory`
- The same commands on a store `s3://BUCKET/PREFIX` with no tag and no
  branch (`content.rs`):
  `store not found at {store}: it has no tag and no branch`
- A writable mount of a store with no header (`mount.rs`):
  `store not found at {store}: it has no header (the tag sys/format); make one with: slicefs seed`

## Stats

`slicefs stats` shows the header after the line `Mounted`. A new store
(`slicefs stats --branch host-a <store>`):

```
Mounted          : no
Store format     : 10
Chunk profile    : 4/8/32 KiB
Feature flags    : incompat refs (needs SliceFS v2.5; known here)
                   incompat engine (needs SliceFS v2.5; known here)
Access           : read-write
```

- `Mounted`: `yes` when a reader holds the store lock, when a mount of the
  store runs on this machine (`ctl/mounted.lock`), or when a branch has a
  writer (its lease).
- `Store format`: the format number, or `none (no store header yet)` for an
  empty store with no header. The read writes nothing.
- `Chunk profile`: the FastCDC min/avg/max of the store, from the `chunks`
  line, or 4/8/32 KiB when there is no chunks line (also for an empty store
  with no header).
- `Feature flags`: `none` (a store that has no flag; every format 10 store
  has `refs` and `engine`), or one line for each flag in the form
  `<class> <name> (needs SliceFS <release>; known here)` or
  `... unknown here)`. The order is compat, then ro_compat, then incompat.
  The first line has the label; the next lines start with 19 spaces.
- `Access`: `read-write`, or `read-only` for a store with an unknown
  ro_compat flag. (A store with an unknown incompat flag is refused, M5.)

With `--json`, the same data is in five fields:

```
  "mounted": false,
  "format": 10,
  "flags": {
    "compat": [],
    "ro_compat": [],
    "incompat": [
      {
        "name": "refs",
        "release": "v2.5",
        "known": true
      },
      {
        "name": "engine",
        "release": "v2.5",
        "known": true
      }
    ]
  },
  "chunk_profile": {
    "min": 4096,
    "avg": 8192,
    "max": 32768
  },
  "access": "read-write"
```

- `format`: the number, or `null` for an empty store with no header.
- `flags`: three lists. Each entry has `name`, `release` and `known`.
- `chunk_profile`: the FastCDC min, avg and max chunk sizes of the store,
  in bytes.
- `access`: `read-write` or `read-only`.

## Metadata maps (store format 9)

This section is the normative definition of the metadata maps of store
format 9 (the maps have not changed since format 8): the layout, the node format, the boundary rule and its constants.
The code is `crates/prolly`. The numbers below come from the run of plan
25-07: `.planning/phases/25-prolly-format-and-layout/runs/layout/decision.txt`
and the CSV files in the same folder. The last line of that file is
`verdict layout=a l=8192 node_max=16384`.

### Design target

- One store holds 1,000,000,000 inodes (files and directories) or more. It is
  a part of a global, decentralized file system.
- No operation loads a whole map into RAM. This holds for mount, stats, GC
  and scrub too. Memory stays bounded at any store size: one path of nodes
  per tree, never all entries.
- Counts come from the counts in the internal entries or from the root
  record (`inode_count`, `logical_bytes`). They never come from a walk of
  all leaves.

### Layout

The layout is **a: five maps, five prolly trees.** The maps are
`inode_data`, `dir_data`, `manifest_data`, `xattr_data` and `refcounts`.
Each map key of the root record points to the root of its own tree.

Key grammar and value encodings of layout a (`||` joins bytes; the code
is `crates/metadata/src/inode.rs`, `dirent.rs`, `xattr.rs` and `store.rs`):

| Map | Key | Value |
| --- | --- | --- |
| `inode_data` | `ino`, 8 bytes, big endian | the inode record, inline, no tag byte (see below) |
| `dir_data` | `ino` of the directory, 8 bytes, big endian, `\|\|` the entry name bytes | child `ino` (8 bytes, little endian) `\|\|` type (1 byte, see below) |
| `manifest_data` | `ino`, 8 bytes, big endian | the 33-byte `ObjectKey` of the file's manifest |
| `xattr_data` | `ino`, 8 bytes, big endian, `\|\|` the xattr name bytes | tag (1 byte) `\|\|` the inline value or the 33-byte `ObjectKey` of a spilled value (see below) |
| `refcounts` | the 33-byte content key | count, `u64`, 8 bytes, little endian |

All keys of one map compare as bytes, so the entries of one directory (or
the xattrs of one inode) are one key range: `ino BE .. (ino + 1) BE`.

**`inode_data` value.** The inode record of `serialize_inode`, little
endian, 56 or 72 bytes; the length tells the two forms apart:

| Bytes | Field |
| --- | --- |
| 0..8 | `ino`, `u64` |
| 8..12 | `mode`, `u32` |
| 12..16 | `uid`, `u32` |
| 16..20 | `gid`, `u32` |
| 20..24 | `nlinks`, `u32` |
| 24..32 | `size`, `u64` |
| 32..40 | `mtime_sec`, `i64` |
| 40..44 | `mtime_nsec`, `u32` |
| 44..52 | `ctime_sec`, `i64` |
| 52..56 | `ctime_nsec`, `u32` |
| 56..60 | `rdev`, `u32` (72-byte form only) |
| 60..68 | `atime_sec`, `i64` (72-byte form only) |
| 68..72 | `atime_nsec`, `u32` (72-byte form only) |

The 72-byte form is written only when `rdev` or the atime is not zero. No
inode is stored as an object of its own.

**`dir_data` entries.** One entry per name. The name is UTF-8, 1 to 255
bytes, so a key is at most 263 bytes. The value is 9 bytes: the child `ino`,
then the type (1 byte, `(mode & S_IFMT) >> 12`, the Linux `DT_*` value: 4 a
directory, 8 a regular file, 10 a symlink; 0 when the child had no inode
when the name was linked). A value of another length is corrupt.

- `.` (the directory itself) and `..` (its parent; the root's `..` is 1)
  are entries of every directory, so an empty directory has two entries.
  "Is a directory" is one read of `ino || "."`.
- A hard link is one more entry: another name with the same child `ino`.
- Readdir is a range scan of the directory prefix, in name byte order (the
  flat maps of format 7 listed in name hash order).
- The names of a directory decide where the node boundaries of its range
  fall, so a user who picks the names of one directory can move them. The
  cost is bounded by `NODE_MAX` and the forced cuts; the boundary salt
  (below) makes the boundaries hard to guess.

**`xattr_data` entries.** One entry per xattr name; no xattr set object
exists. The name is UTF-8, 1 to 255 bytes (Linux `XATTR_NAME_MAX`). The
value is a tag byte, then:

- tag 0 then the value bytes, when the leaf entry (4 + key + 1 + value
  bytes, that is 4 + 8 + name + 1 + value) fits `MAX_ENTRY` (2,048);
- tag 1 then the 33-byte `ObjectKey` of the value, else. The value is
  stored like file content (FastCDC chunks and a manifest) and read by
  range.

The tag depends only on the name and value lengths, so equal xattrs give
equal trees. listxattr is a range scan of the inode prefix, in name byte
order. A spilled value is metadata: the GC mark reaches it through the
xattr tree, and it has no `refcounts` row.

The decision came from three layouts, tested on the same edit scripts:

- **a:** five trees, as above.
- **b:** one namespace tree, keys `0x01 || ino || kind` (kind 0 inode, 1 dir,
  2 manifest, 3 xattr) and `0x02 || content key` for refcounts.
- **c:** the same namespace tree, but the refcounts in their own tree.

Directory entries are stored by name (owner decision of Phase 26, issue
#215): one entry per name, in place of one list object per directory. The
longest key is 263 bytes, below `MAX_KEY` (1,024).

Refcounts are a prolly map like the others (D-04). Issue #165 may remove the
map later.

The rules were fixed before the run (`prereg.txt`, `decide.py`) and the run
did not change them. Rows: the Boost trees 1_84_0 and 1_85_0, and synthetic trees of
1,000,000 and 10,000,000 files; 10 commits per row, one process per row, in
Docker on disk-backed storage (`scripts/prolly-bench/layout.sh`; the rules are
in `scripts/prolly-bench/decide.py`). Layout b and c were measured against a
at the Dolt config (L 4,096, NODE_MAX 16,384):

| Rule | Limit | Layout b | Layout c |
| --- | --- | --- | --- |
| Mean ratio of nodes read and written per commit, 6 small rows | at most 0.80 | 0.681 pass | 0.700 pass |
| Mean ratio of CPU per commit, 6 small rows | at most 1.25 | 0.825 pass | 0.948 pass |
| Largest ratio of bytes written, 6 large rows | at most 1.10 | 0.912 pass | 0.906 pass |
| Nodes at 1,000,000,000 inodes, not more than a (47,291,816) | at most 47,291,816 | 48,922,745 fail | 48,428,987 fail |

Neither b nor c qualified, so the layout is a. b and c touch about 30% fewer
nodes for a small commit, but at 1,000,000,000 inodes they need 3.4% (b) and
2.4% (c) more nodes than five separate trees. The rule says "not more", and
the rule decided.

Two limits of the data. The Boost refcounts are empty, because the product
writes no refcounts today. So the refcount signal, and the comparison of b
against c, come from the synthetic rows only (2 refcount keys per file). The
CPU columns are noisy: the host had a high load during the run. They only
guard; the node and byte counts decided.

Effect on the GC mark: one walk per tree, five walks in all. Each tree has one
value type, so there is no dispatch on a kind byte. Memory stays one path of
nodes per tree.

### Root record

The root record of this build has 197 bytes (little endian, fixed width):

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 8 | `ROOT_DIR_INO` |
| 8 | 8 | `NEXT_INO` |
| 16 | 33 | `INODE_DATA` |
| 49 | 33 | `DIR_DATA` |
| 82 | 33 | `MANIFEST_DATA` |
| 115 | 33 | `XATTR_DATA` |
| 148 | 33 | `REFCOUNTS` |
| 181 | 8 | `LOGICAL_BYTES` |
| 189 | 8 | `INODE_COUNT` |

There is one inode map. The duplicate `inode_map` of earlier builds is gone
(D-06); `NEXT_INO` stays in the record. Each of the five 33-byte fields is the
`ObjectId` of the root node of its prolly tree. The empty tree is the empty
leaf, so every field always has a root. (Layout b would have had 65 bytes and
layout c 98 bytes.)

At load, the root object of each of the five fields must start with the
node magic `SPT1` (one read per field). A record of another size, or a field
that is not a tree root, is refused. A store of an interim build (format 8
before the release of prolly maps) had flat maps in these fields. Its
header has format 8, so every command refuses it at the header (M2)
before the root record loads. A mount of a format 9 header whose root
record has flat maps is refused with M19. Both write
nothing to its segments or packs. There is no read path for flat maps.

### Node format

A node is one chunk-store object. A child pointer is the child's `ObjectId`
(33 bytes), and the root of a tree is one `ObjectId`. Nodes are not cut again
by FastCDC.

Header, 10 bytes:

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 4 | magic `SPT1` |
| 4 | 1 | rule version `u8` (1) |
| 5 | 1 | level `u8` (0 for a leaf) |
| 6 | 4 | entry count `u32`, little endian |

Leaf entry (level 0): key length `u16` LE, value length `u16` LE, key, value.

Internal entry (level 1 and up): key length `u16` LE, the last key of the
child, the child `ObjectId` (33 bytes), the number of leaf entries under the
child `u64` LE.

Keys are strictly ascending in every node. A reader checks:

- the magic, and the rule version (a node of another version is refused);
- the node size, up to 32,768 bytes (`MAX_NODE_MAX`); a writer of this
  format makes nodes up to `NODE_MAX` (16,384 bytes);
- the key and entry limits (`MAX_KEY`, `MAX_ENTRY`) and the order of the keys;
- the count of entries against the bytes of the node (no bytes left over,
  an internal node has at least one entry);
- each child against the parent entry: its last key, its first key above the
  last key of the previous sibling, and its leaf entry count.

A node that fails a check is damaged data, never a panic.

### Boundary rule

The rule decides where a node ends. It is the size-aware key splitter of Dolt
with a Weibull CDF of shape 4, in integer math only. The same input gives the
same cut points on every platform.

After an entry that grows a node in progress from `before` to `after` bytes
(the node size counts the header), in this order:

1. An internal node never ends after its first entry.
2. If `after > NODE_MAX - MAX_ENTRY`, the node ends (the forced cut).
3. If `after < NODE_MIN`, the node does not end.
4. Else the node ends if and only if `h < T(before, after)`.

`h` is the boundary hash, a 32-bit number. `T` is the threshold:

`T = 2^32 - E(delta)`, and
`delta = floor(((after^4 - before^4) * 2^32) / L^4)`, in 128-bit integers.

`E(delta)` is `e^-x * 2^32` for `x = delta / 2^32`:

- `i = delta >> 32`. If `i >= 23`, `E` is 0.
- `j` = the top 10 bits of the low 32 bits of `delta`, and `r` = the low 22
  bits.
- `frac = F[j] - (((F[j] - F[j+1]) * r) >> 22)`.
- `E = (I[i] * frac) >> 32`, with the product in 128 bits.

The tables are `I[i] = round(2^32 * e^-i)` for i = 0 to 22 and
`F[j] = round(2^32 * e^(-j/1024))` for j = 0 to 1024 (rounded half up). They
are in `crates/prolly/src/rule_table.rs`. The script
`scripts/prolly-table/gen_table.py` makes them with 60 decimal digits, and
`gen_table.py --check` compares the file with its output. The BLAKE3 hash of
the table bytes (`I` then `F`, each value as `u64` little endian) is
`6a72017ef6d3d7daf2ea9385afe01ac20fd4bf85610a5179c9bc7384bcc369e4`. The test
`golden_root` pins this hash.

The error of `T` against the real formula `1 - e^-((after^4 - before^4) /
L^4)` is at most 2^-22 (about 2.4e-7); the test `fixed_point_matches_float`
checks it. The measured maximum is 1.2e-7. In 1,000,000 random cut decisions
the integer rule and the float rule differ in none.

The boundary hash is the first 4 bytes, little endian, of BLAKE3 over the byte
`level + 1` and then the key. The level byte makes every level cut on its own
bits. The hash never reads the value, so the boundaries depend on the keys and
on the entry lengths only. With a salt, BLAKE3 runs in keyed mode (see
"Boundary salt").

The rule has a version byte, in every node header. This text defines rule
version 1. A change of the table, the formula or the constants is a new rule
version.

### Constants

| Constant | Value |
| --- | --- |
| `WEIBULL_L` (L) | 8,192 |
| `WEIBULL_K` | 4 (the code writes `x*x*x*x`) |
| `NODE_MAX` | 16,384 bytes |
| `NODE_MIN` | 512 bytes |
| `MAX_ENTRY` | 2,048 bytes |
| `MAX_KEY` | 1,024 bytes |
| `NODE_HEADER` | 10 bytes |
| `MAX_NODE_MAX` (largest node a reader accepts) | 32,768 bytes |
| `RULE_VERSION` | 1 |

The mean node is about 0.906 x L, about 7.4 KB. The forced cut is at
`NODE_MAX - MAX_ENTRY` = 14,336 bytes.

Why L and `NODE_MAX` were chosen. Each node is one object in the chunk index,
and the index keeps the full ID of each object. So the number of nodes at
1,000,000,000 inodes is a real cost. The rule of plan 25-07 compared three
configs on the layout a trees:

| Config (L / NODE_MAX) | Nodes at 1B | Ratio to Dolt | Bytes written, mean of 3 rows | Ratio | CPU, mean of 3 rows | Ratio | Forced cuts / nodes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 4,096 / 16,384 (Dolt) | 47,291,816 | 1 | 1.27 MB | 1 | 41.5 ms | 1 | 0.00000 |
| 8,192 / 16,384 | 23,479,915 | 0.4965 | 2.14 MB | 1.683 | 68.0 ms | 1.639 | 0.00011 |
| 8,192 / 32,768 | 23,479,815 | 0.4965 | 2.14 MB | 1.683 | 66.8 ms | 1.610 | 0.00000 |

A config replaces Dolt if its forced cuts are at most 0.5% of the nodes, its
nodes at 1B are at most 0.65 of Dolt's, its bytes at most 2.5 times and its CPU
at most 2.0 times. Both 8,192 configs qualify. Their node counts differ by 100
nodes, so the smaller `NODE_MAX` wins: 16,384. The price is about 68% more
bytes and about 64% more CPU for a small commit (an absolute 2.14 MB and 68
ms); the gain is half the nodes.

`NODE_MIN` is the Dolt value. `MAX_ENTRY`, `MAX_KEY` and the forced cut at
`NODE_MAX - MAX_ENTRY` are SliceFS limits: Dolt cuts after the entry that
passes its maximum, and SliceFS never lets a node pass `NODE_MAX`. A key with
a name suffix (263 bytes) fits under `MAX_KEY`, and an internal entry of the
longest key is below `MAX_ENTRY`.

The constants decide every node ID. After the format freeze, a change is a new
rule version and a copy migration of every store.

### Boundary salt

A store may have a boundary salt: the header line `boundary-salt` and the
ro_compat flag of the same name (see "Header file" and "Flag list"). The salt
is the key of keyed BLAKE3 in the boundary hash. It enters nothing else:
stored keys do not change.

- The default is no salt. Then the same metadata gives the same node IDs in
  every store.
- A reader needs no salt, because it follows the keys of the nodes and does
  not cut. A writer must use the salt of the store, so a build that does not
  know the flag must not write (the flag is ro_compat).
- The salt of a store is fixed when the store is made. A rebuild with
  another salt is a later command (D-11).

Accepted risk. In an unsalted store, a user who can pick names or keys can
search for keys with a low boundary hash (grinding) and make many nodes of
about `NODE_MIN` bytes, so the tree has more nodes than it should. The harm
has a bound: no node is above `NODE_MAX`, no node is below `NODE_MIN` except
the last of a level, and the tree never breaks. The salt stops a search made ahead
of time for all stores. It does not stop a user who can read the `FORMAT` file
of the store.

### Scale at 1,000,000,000 inodes

Method (D-05). A 10,000,000-file base tree of each map was built and measured.
For each tree: entries per leaf `e` = entries / leaves, and fanout `f` =
leaves / nodes of level 1. The entries are scaled to 1,000,000,000 inodes, the
leaves are `ceil(entries / e)`, and each level above is `ceil(previous / f)`
until one node is left. The nodes are the sum of the levels, and the depth is
the number of levels. No tree of 100,000,000 or 1,000,000,000 entries was
built.

Result for layout a at L 8,192 and `NODE_MAX` 16,384 (the `extrapolation`
lines of `decision.txt`):

| Map | Entries | Depth | Levels, leaves to root | Nodes |
| --- | --- | --- | --- | --- |
| `inode_data` | 1,000,000,000 | 5 | 6,048,100 / 40,600 / 273 / 2 / 1 | 6,088,976 |
| `dir_data` | 100,036,700 | 4 | 604,900 / 4,400 / 33 / 1 | 609,334 |
| `manifest_data` | 899,963,300 | 5 | 5,448,000 / 37,600 / 260 / 2 / 1 | 5,485,863 |
| `xattr_data` | 49,818,700 | 4 | 302,300 / 2,100 / 15 / 1 | 304,416 |
| `refcounts` | 1,799,926,600 | 5 | 10,880,200 / 110,000 / 1,113 / 12 / 1 | 10,991,326 |
| Total | | | | 23,479,915 |

The entry counts follow the mix of the synthetic base tree (2 refcount keys
per file). The table was measured with the key grammar of Phase 25 (one
`dir_data` entry per directory, 33-byte values); with the final grammar
above (one entry per name, inline inode records) the node counts differ.
They were not measured again. The refcount line is from synthetic data
only. At the Dolt config the same method gives 47,291,816 nodes.

One change at 10,000,000 files touches 52 nodes (median of 10 commits, nodes
read and written; Dolt config: 63).

### This build and the prolly maps

This build keeps the five maps in the prolly trees of this section
(`crates/prolly`, used through `crates/metadata/src/pmap.rs`) in the commit,
read, GC and rehash paths. The pending edits of each map are in an overlay
in RAM until a flush or a commit applies them to the tree; reads go through
a node cache with a byte cap (`--meta-cache-size`, default 64 MiB). The
protocol is in [Metadata maps](metadata-maps.md).

An interim build before it wrote format 8 with flat maps. No release had
that form. This build refuses it at the header (M2), because its format
number is 8.

## Commits and refs (store format 9)

This section gives the bytes of the commit object, of the ref registry and of
the `RootUpdate` record, and the files of the refs in the store. The design is
in [registry.md](registry.md). All integers are little endian. A key is an
`ObjectKey` of 33 bytes (`KEY_BYTES`): the hash tag, then the 32-byte digest.

### Commit object

The code is `crates/metadata/src/commit.rs` (`Commit::encode`,
`Commit::decode`). `n` is the parent count and `m` is the message length.

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 18 | prefix: `slicefs-commit-v1` and a zero byte (`COMMIT_PREFIX`) |
| 18 | 1 | version, 1 (`COMMIT_VERSION`) |
| 19 | 33 | tree: the key of the root record of the tree |
| 52 | 1 | parent count `n`, 0 to 255 |
| 53 | 33 × `n` | the parent commit keys |
| 53 + 33`n` | 8 | time, `u64`, Unix seconds |
| 61 + 33`n` | 16 | node ID of the store that made the commit (the `node` line of `FORMAT`) |
| 77 + 33`n` | 4 | message length `m`, `u32`; 0 is no message |
| 81 + 33`n` | `m` | message, UTF-8 |

- A commit with no parent and no message has 81 bytes. The largest commit
  has 255 parents and a message of 64 KiB (`MAX_MESSAGE`, 65,536 bytes):
  74,032 bytes (`MAX_COMMIT_BYTES`).
- An empty message is written as length 0. The decoder gives an error for a
  wrong prefix, a version that is not 1, a message over `MAX_MESSAGE`, a
  message that is not UTF-8, bytes after the message, and an input that is
  too short. It reads no length before it checks it against the bytes that
  are left.
- `write_commit` stores the bytes as a value, as file content is stored: a
  manifest node and the chunks that it names. The commit key is the key of
  the manifest node. `read_commit` refuses a value over `MAX_COMMIT_BYTES`
  from its length, before it reads the bytes.
- The prefix keeps commit bytes apart from every other object kind: a node of
  another kind never decodes as a commit.

### Registry entry

One ref. The code is `crates/metadata/src/registry.rs` (`RefEntry::encode`,
`RefEntry::decode`). `p` is 33 when flag bit 0 is set, else 0.

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 16 | ref ID (`RefId`, a UUIDv7) |
| 16 | 1 | kind: 0 branch, 1 tag, 2 pin, 3 temp (`RefKind`) |
| 17 | 1 | flags: bit 0 set when a parent follows; the other bits must be 0 |
| 18 | 33 | target: the key of a commit object |
| 51 | 8 | `created_at`, `u64`, Unix seconds |
| 59 | `p` | parent: the commit that the ref was made from, only when bit 0 is set |
| 59 + `p` | 2 | property count, `u16`, at most 64 (`MAX_PROPS`) |
| 61 + `p` | | the properties, sorted by key; each key is larger than the key before it |

Each property is: key length (1 byte, 1 to 64, `MAX_PROP_KEY`), the key
(UTF-8), value length (`u16`, 0 to 1,024, `MAX_PROP_VALUE`), the value
(UTF-8).

- An entry with no parent and no property has 61 bytes (`MIN_ENTRY`).
- The decoder gives an error for an unknown kind, an unknown flag bit, a
  property count over 64, a key or value length out of its range, text that
  is not UTF-8, a key that is not larger than the key before it, bytes after
  the last property, and an input that is too short.
- SliceFS uses three property keys. `name` is the name of the ref. Two keys
  are reserved: `default` (`PROP_DEFAULT`) marks the default branch: its value must be `1`,
  and only a branch can have it. `expires` (`PROP_EXPIRES`) is the end time
  of the ref, in decimal Unix seconds. A write of an `expires` value that is
  not decimal digits is refused (`RefEntry::validate`). The decoder accepts
  such a value, and the ref then has no end time.

### Registry checkpoint

The whole registry. It is the registry field of each `RootUpdate` record.
The code is `Registry::encode_checkpoint` and `Registry::decode_checkpoint`
in `crates/metadata/src/registry.rs`.

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 1 | version, 2 (`CHECKPOINT_VERSION`) |
| 1 | 8 | high-water time, `u64`, Unix seconds |
| 9 | 4 | ref count, `u32` |
| 13 | | for each ref, sorted by ID from low to high: entry length (`u32`), then the entry |

- A registry with no refs gives 13 bytes. A tag with a 2-byte name and no
  parent adds 74 bytes: 4 for the length and 70 for the entry.
- The decoder refuses a version that is not 2 (also the version 1 of older
  builds), a ref count that the bytes left cannot hold (each ref needs at
  least 4 + 61 bytes), an ID that is not larger than the ID before it, more
  than one entry with the `default` property, a bad entry, and bytes after
  the last entry.
- The decoder does not check the two caps. A write checks them: a new ref
  is refused when the registry holds 16,384 refs (`MAX_REFS`), and a change
  is refused when the checkpoint would be over 32 MiB
  (`MAX_CHECKPOINT_BYTES`, 33,554,432 bytes). The checks are in
  `put_checks` and `update_ref` of `crates/metadata/src/store.rs`.

### RootUpdate record

The payload of a segment record of type 0x02 (`RootState`, version 2). The
code is `RootState::encode` and `RootState::decode` in
`crates/metadata/src/segment/mod.rs`.

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 1 | version, 2 (`ROOT_STATE_VERSION`) |
| 1 | 16 | owner: the ID of the ref that owns the head; all zero bytes for no ref (`RefId::NIL`) |
| 17 | 33 | head commit key |
| 50 | 33 | tree root key: the root record of the head commit |
| 83 | 4 | registry length `r`, `u32` |
| 87 | `r` | the registry checkpoint |

- The fixed part has 87 bytes (`ROOT_STATE_HEAD`). The decoder refuses a
  version that is not 2, a payload shorter than 87 bytes, and a length `r`
  that is not equal to the bytes after offset 87.
- The record frame is the frame of every segment record (`frame_record`):
  type (1 byte), payload length (`u32`), sequence number (`u64`), payload,
  CRC32C (`u32`) over the bytes before it. The reader takes a payload of at
  most 64 MiB (`MAX_PAYLOAD`), and the writer refuses a larger one. The
  checkpoint cap is half of it, so a `RootUpdate` with the largest
  checkpoint fits.
- The two registry records between commits have the same frame. `RefPut`
  (type 0x05) has one registry entry as its payload (the bytes of
  `RefEntry::encode`). `RefDel` (type 0x06) has exactly the 16 bytes of the
  ID of the removed ref.
- A record with a good CRC and a good sequence number that does not decode
  is `SegmentEntry::Bad`. The scan refuses the store; it never skips the
  record (`scan_store`).

### Ref files in the store

`roots/<id>.lock` is the lock file of one ref. `<id>` is the ref ID in its
hyphenated text (`RootLock::path` in `crates/slicefs/src/roots.rs`). The
lock is a `flock` on the file, never the file alone: a file that no process
holds means "not mounted".

| Holder | How | When |
| --- | --- | --- |
| A writable mount | exclusive; it makes `roots/` and the file | for the life of the mount |
| A tag or a pin mount, and a mount of a store that this release can only read | shared; only when the file is already there; it makes nothing | for the life of the mount |
| `root delete`, `pin rm` and the expiry pass | exclusive; it makes the file | around the `RefDel` record, then it removes the file |
| `root list`, the sweep of temp refs, and the checks of `root delete` and `pin rm` | a test only (`RootLock::is_held`): take the lock and drop it at once | one moment |

A holder that keeps the lock for more than 250 ms makes a take fail. On a
file system with no `flock` there is no lock.

`ctl/` is the request spool of a mount (`crates/slicefs/src/ctl.rs`):

- A mount of a store that this release can write makes `ctl/` with mode
  0700, or sets that mode. A `ctl/` that is not a directory, or whose owner
  is not the user of the mount, refuses the mount. The mount removes every
  file in `ctl/` except a regular `server.lock`.
- `ctl/server.lock`: the request thread holds an exclusive `flock` on it
  for its whole life. A client tests it with one shared take and no retry,
  and never makes the file. The open follows no symlink.
- A request has five file names (seven for a list request, see below).
  `<id>` is a UUIDv7 in its hyphenated text. The client writes `<id>.req.tmp` and renames it to `<id>.req`. The server
  renames `<id>.req` to `<id>.running` (the claim), runs the request, writes
  `<id>.res.tmp` (mode 0600, made new, so a symlink is not followed),
  renames it to `<id>.res`, and removes `<id>.running`. The client reads
  `<id>.res` and removes it.
- The reply to a list request (`root list`, `pin list`) has one more file:
  `<id>.res.bin` holds the raw bytes of the registry checkpoint, not hex.
  The server writes it before `<id>.res`, with the same rules:
  `<id>.res.bin.tmp` (mode 0600, made new) and a rename. The JSON reply
  holds only the length of these bytes. The client opens `<id>.res.bin`
  with no symlink followed, and refuses it when it is not a regular file of
  that length, or when the length is more than the registry cap (32 MiB).
  It removes the file in each case. When the server cannot write the bytes,
  the reply is an error; when it cannot write the reply, it removes the
  bytes. So the mount holds the checkpoint bytes and, for a short time
  while it encodes them, one copy of the registry: at most about 64 MiB at
  the registry cap. The client holds the bytes and the decoded registry.
- A request and a reply are JSON with `schema` 1. The server reads at most
  1 MiB of a request (`MAX_BODY`). No request file and no reply file is
  synced: they are not durable state.
- A mount of a store that this release can only read makes no `ctl/`.

## Format policy

- The format number changes when an older SliceFS cannot parse the
  header safely, or when the metadata layout changes as a whole.
- Any other change of the store adds a flag, by the rule of the flag list.
- The format number is separate from the release number.
- A store of another format number is refused. There is no migration.
- The store has other version numbers inside it: packs and the chunk index
  have version 2, the index MANIFEST (`SFMF`) has version 1, and the runs
  (`SFRN`) have version 2. They are part of the store format. Thus a change
  of one of them needs a flag or a new format number, by this policy.
- Store format 8 is the format of the prolly metadata maps (issue #215). The
  owner chose a new format number over an incompat flag on format 7 in the
  Phase 25 discussion (2026-11-26), because every metadata map changes. The
  release v2.3.0 refuses format 8 at the first line (M3 of that release),
  and this release refuses format 7 with M17, which points to
  `docs/user/upgrade.md`. The number stays separate from the release number
  (the flag lines carry the release words).
- Store format 9 adds the node ID and the ref registry (Phase 31, REG-03).
  A store of format 8 or older is refused (M2), with no migration, and an
  older SliceFS refuses format 9 by the number (M3) and by the incompat flag
  `refs` (M5). The format 8 layout of the metadata maps did not change.
- The format is not frozen yet.
