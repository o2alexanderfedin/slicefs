# The tar view of a commit

A tar view is a second form of the tree of one commit: the bytes of a tar
archive of the tree. A commit object can link one view
(`decision tar-view = opt-in-manifest-format-11`). The view keeps the tar
header blocks as new chunks. For the data of a file it keeps the chunk ids
that the file has already. Thus no file data is stored two times.

This page gives the rules of the canonical tar writer, the walk of a stored
tree, the stored view, the import view, and the commands that use them. The
code is in `crates/slicefs/src/tar/`. The bytes of the commit object are in
[store-format.md](store-format.md#commit-object).

| Part | Code | What it does |
|---|---|---|
| canonical writer, version 1 | `crates/slicefs/src/tar/canon.rs` | makes the same tar bytes from the same list of entries |
| walk of a stored tree | `crates/slicefs/src/tar/tree.rs` | gives the canonical tar of a stored tree to a sink |
| stored view | `crates/slicefs/src/tar/view.rs` | keeps the tar bytes as an SFM1 manifest (the manifest form of a file) |
| scanner | `crates/slicefs/src/tar/scan.rs` | reads a ustar, GNU or pax archive for `slicefs import` |
| import | `crates/slicefs/src/import.rs` | makes a tree, and with `--tar-view` a view, from a tar archive |
| mount of a view | `crates/slicefs/src/tar/mount.rs` | shows a view as one read-only file (`mount --tar`) |

## The canonical tar writer, version 1

The writer is a function of a list of entries only. The same entries give
the same bytes on each host and in each release. It uses only the Rust
standard library, so an update of a crate cannot change its bytes
(`decision tar-writer = ustar-pax-overflow-v1`).

The rules below are a one-way contract. The golden vectors in
`crates/slicefs/tests/fixtures/tar-v1/` are part of it. A change of one byte
needs a version 2 writer. Version 1 never changes.

1. POSIX ustar headers: magic `ustar` and NUL, version `00`. A pax extended
   header (type flag `x`) comes before the ustar header only when a value
   does not fit: a path of more than 100 bytes, a link target of more than
   100 bytes, a size of 8 GiB (8^11 bytes) or more, a uid or gid above
   0o7777777, or an mtime below 0 or at 8^11 or above. The ustar `prefix`
   field is not used (all NUL).
2. The pax header has the name `././@PaxHeader`, uid 0, gid 0, mode 0o644,
   mtime 0, and the size of its records. The records come in this order,
   each only when it is necessary: `hdrcharset` (rule 14), `path`,
   `linkpath`, `size`, `uid`, `gid`, `mtime`. There is no `atime`, `ctime`
   or `SCHILY` record. A record is `"<len> <key>=<value>\n"`. `<len>` is the
   decimal length of the full record, with its own digits. NUL bytes pad the
   records to a 512-byte boundary.
3. Number fields are octal digits with leading zeros, then one NUL: mode,
   uid and gid have 7 digits; size and mtime have 11 digits. The checksum is
   6 octal digits, NUL and a space. It is the sum of the header bytes, with
   the checksum field read as 8 spaces. `devmajor` and `devminor` are 7 octal
   digits and NUL for a char or block device, else 7 zeros and NUL.
4. The owner is the numeric uid and gid. `uname` and `gname` are all NUL.
   The mode field holds only `mode & 0o7777`.
5. Order: depth first, the entries of a directory in byte order of their
   names, a directory before its children, no entry for the root. Paths are
   relative, with no `./` at the start. A directory path ends with `/`.
6. Types: file `0`, hard link `1`, symlink `2`, char device `3`, block
   device `4`, directory `5`, FIFO `6`. Tar has no type for a socket.
7. Data: the file bytes, then NUL bytes to the next 512-byte boundary. The
   end is two zero blocks of 512 bytes. There is no padding to a record of
   10,240 bytes.
8. Version 1 has no extended attributes.
9. The golden vectors are part of the contract.
10. When a pax record holds a value, the ustar field holds: `name` = the
    first 100 bytes of the path; `linkname` = the first 100 bytes of the
    target; `size`, `uid`, `gid`, `mtime` = all octal zeros. A reader that
    ignores pax thus gets a safe wrong value, but never a wrong length.
11. `size` is 0 for a directory, a symlink, a hard link, a device and a
    FIFO. The target of a symlink or a hard link goes in `linkname` (or in
    the pax record `linkpath`).
12. mtime is in whole seconds. The writer drops the stored nanoseconds.
13. A name field of exactly 100 bytes has no NUL at its end.
14. Names and targets are bytes (`decision seed-non-utf8 = keep-raw`). A
    name of at most 100 bytes goes into the ustar field as it is, with no
    pax record. When a `path` or `linkpath` record holds a value that is not
    UTF-8, the pax header gets one `hdrcharset=BINARY` record as its first
    record. The values are then the raw bytes. A pax header with only UTF-8
    values has no `hdrcharset` record.

GNU tar 1.34 and bsdtar 3.5.3 read the golden vectors (the test
`tar_golden_tests`). GNU tar 1.34 writes a warning for the `hdrcharset`
record and extracts the raw bytes correctly.

## The walk of a stored tree

`walk_tree` visits a stored tree and gives the bytes of the writer to a
sink (`TarSink`): a stream (`StreamSink`) or a stored view (`ViewSink`). The
bytes come from the stored tree only, never from a source directory.

- The walk uses the order of rule 5. It holds one path and one resume name
  for each directory level (a stack). It never holds a list of a directory
  or of the tree: the read of a directory continues after the last name that
  the walk visited.
- The first path of an inode with more than one link is a full entry. Each
  later path is a hard link entry to the first path. The map of first paths
  has no count limit: above a RAM budget (default 64 MiB) it moves to sorted
  files in a scratch folder (`SpillMap`). Thus the tar does not depend on a
  RAM limit.
- Names and link targets are bytes.
- A char or block device gets the major and minor numbers of its stored
  `rdev` (`rdev_numbers`). The store keeps `rdev` in the form of the Linux
  kernel `new_encode_dev`: bits 8 to 19 hold the 12-bit major number, and
  bits 0 to 7 and 20 to 31 hold the 20-bit minor number.
- A socket is not written. The walk counts it.
- A file whose stored size is not the length of its content is an error.

## The stored view

A stored view is the canonical tar of a stored tree, kept as an SFM1
manifest. Version 2 of the commit object links the root node of this
manifest (view kind 1, `VIEW_TAR_V1`).

- The literal bytes (headers, padding and end blocks) go through a
  `FileWriter`. The writer cuts them into new chunks.
- The data of a file goes into the manifest as the level-0 chunks of the
  file, by id (`FileWriter::push_chunk`). No file byte is read, hashed or
  stored again.
- Thus a view and a new stream of the same tree have the same bytes, and two
  seeds of one tree give the same view root.
- A view of N files with data has about N + 1 literal chunks. It has more
  only when a run of literal bytes is longer than the maximum chunk of the
  profile (for example a long run of empty files or directories). For a tree
  of many small files, the view thus adds about one chunk next to each file
  chunk. The literal chunks are small (headers).
- The RAM of a build is the RAM of the walk and of one `FileWriter`. It does
  not get larger with the size of a file or of the tree.
- The collector, the snapshot object, the closure walk of a tag of an older
  commit, scrub and rehash follow the view link (see "Commit object" in
  [store-format.md](store-format.md#commit-object)). A tag mount thus reads
  the view through the snapshot object of the tag.

`slicefs seed --tar-view` makes a view of the seeded tree before the commit.
The build uses a new scratch folder for each run in the temporary folder of
the system and removes it at the end.

A tag never changes. A repeat of a seed or an import with `--tar-view` and
`--name X`, where the tag `X` has the same tree, gives one of these results:

| The tag `X` | `seed --tar-view` | `import --tar-view` |
|---|---|---|
| has the same view root | success: the command prints the tag and the note of the same tree | success: the command prints the tag and the note of the same tree |
| has no view | error: `the tag X exists with the same tree but has no tar view; use another name` | error: `the tag X exists with the same tree but has no tar view; use another name` |
| has another view (for example an import of other tar bytes of the same tree) | success, as for the same view root | error: `the tag X exists with the same tree but has another tar view; use another name` |

The repeat check of `seed --tar-view` is looser than the check of
`import --tar-view`. A repeat runs on hash-only fronts (see
[chunk-store.md](chunk-store.md)). For a seed,
the content front keeps no file content, and the view build reads file
content. Thus a seed repeat makes no view: it compares the tree, and it
checks that the tag has a view. It takes each view of the tag as the same.
An import makes its view from the tar bytes in the pass, so an import repeat
also compares the view roots.

A commit with the same tree as the head writes no commit object. Thus a view
for such a commit is dropped. A seed always makes a new tree, so this does
not occur for a seed.

## The import view

`slicefs import STORE TARFILE` reads a tar archive in one pass with no seek.
`-` reads stdin. The command makes the tree of the members and publishes one
tag with a snapshot object and no parent, as a seed does.

The scanner reads ustar, GNU and pax archives:

- It checks each header: the checksum, each number (octal or base-256, with
  overflow checks), the magic and the type flag. A bad header stops the scan
  with an error that gives the byte offset of the header.
- pax `x` records apply to the next member. pax `g` records apply to all
  later members, until a later `g` record with the same key. An empty value
  of a key that the scanner uses is refused.
- The scanner uses the pax keys `path`, `linkpath`, `size`, `uid`, `gid` and
  `mtime`. It takes `mtime` in whole seconds (the floor of the value). It
  reads `uname`, `gname`, `hdrcharset` and unknown keys and drops them.
- The scanner holds one header block and at most 1 MiB of member metadata
  (`MAX_META`). It never holds file data.
- Refused: sparse members, multi-volume members, unknown type flags, data on
  a member that is not a file, a stream that ends before the two zero
  blocks, a lone zero block, and a header with no ustar or GNU magic.

The tree rules (D-5):

- A path is normalized: `.` parts, repeated `/` and a `/` at the end are
  removed. An absolute path or a `..` part makes the import fail.
- A later member at the same path wins: a file over a file, a file over a
  directory (the subtree is removed), a directory over a file. A directory
  member over a directory sets its mode, owner and mtime, and keeps its
  entries.
- A parent directory that no member names gets mode 0755, uid 0, gid 0 and
  mtime 0. The root gets the same, unless a `./` member sets it. A parent
  that is not a directory (a file or a symlink) is replaced by such a
  directory. A symlink is never followed.
- A hard link names a path that is in the tree when the member comes. A hard
  link to a path that is not in the tree, or to a directory, makes the import
  fail.
- A directory keeps the mtime of its last member.
- A char or block device is stored with its numbers in the stored form of
  `rdev` (see "The walk of a stored tree" above).
- A failed import publishes nothing. The error names the byte offset of the
  member and its path: `import: the member at byte OFF (PATH): CAUSE`.

With `--tar-view`, the view of the commit is the input, byte for byte. Each
byte that the scanner reads (headers, padding, end blocks, and the bytes
after the end blocks) goes to a `ViewSink` as literal bytes. The data of a
file goes through the chunker one time, and the view gets the chunks of the
file by id. So `slicefs root tar` of an import view gives the input bytes
again. These bytes can differ from the canonical tar of the same tree.

RAM does not get larger with the archive: the scanner holds at most 1 MiB of
member metadata, a file goes through the chunker with a fixed buffer, and
the tee (the reader that copies each byte to the view) holds no bytes.

## `slicefs root tar`

`slicefs root tar STORE REF [-o FILE]` writes the tar of the commit of a
ref.

- When the commit has a view, the command writes the stored bytes of the
  view. Else it streams the canonical tar of the tree of the commit. For a
  seeded tree the two give the same bytes.
- The command holds the commit while it reads, so a collector keeps it, also
  when the ref is deleted. It takes no lock, so it also runs while the store
  is mounted.
- For a branch, it writes the last commit. It does not write the changes of
  a mount that are not committed.
- `-o FILE` writes to `FILE`. The command makes the file at the first byte,
  so a wrong `REF` does not change a file that is there. On an error, the
  command removes the file. With no `-o`, or with `-o -`, the output is
  stdout.

## `slicefs mount --root REF --tar`

`slicefs mount MOUNTPOINT --store STORE --root REF --tar` opens the commit
of a tag or a pin as a fixed-commit mount and shows one read-only file.

- The file is `NAME.tar`, where `NAME` is the name of the tag or pin.
  The file is `ID.tar`, with the ID text of the ref, in these cases: the
  ref has no name, the name has a `/`, or the name with `.tar` is longer
  than 255 bytes.
- The bytes of the file are the stored view of the commit: the same bytes as
  `slicefs root tar`. A read at an offset reads only the chunks of the view
  that it needs. Nothing reads the whole view, and nothing makes a view at
  read time.
- The file has mode 0444 and inode 2. A write open, or an open with
  `O_TRUNC`, gives `EROFS`.
- Each reply has a time to live of 365 days (`FIXED_TTL`), and an open keeps
  the page cache of the kernel (`FOPEN_KEEP_CACHE`). Thus the kernel reads
  each page of the view one time.
- At the start the mount prints `Tar view: NAME.tar (N bytes), read-only.`
- The mount takes the hold lease of a fixed-commit mount and no store lock.
- The open of the mount reads one snapshot object with one GET and reads no
  pack table. On S3 the open also reads the store header 5 times (#547).
  Each header read also does one GET of the pack-list object of the commit
  of `sys/format`.

The mount refuses these cases, with exit status 1, and writes nothing:

| Case | Message |
|---|---|
| the commit has no stored view | `REF has no stored tar view; make one with slicefs seed --tar-view or slicefs import --tar-view` |
| the ref is a branch | `--tar mounts a tag or a pin (a fixed commit); REF is a branch` |
| `--tar` with another mount mode | `--tar needs --root TAG (a tag or a pin); it cannot be used with --commit, --temp, --read-only, --follow-interval or --force-takeover` |

## Questions of the owner and their state

The coordinator answered two questions on 2026-12-12. Store format 11 is
frozen. The golden vectors (the expected bytes of the tests) of
`crates/slicefs/tests/tar_golden_tests.rs` fix the bytes of version 1 of the
tar view. Thus these answers stay. A change of an answer needs a version 2
writer.

- Q-49-1, bytes that are not UTF-8 in pax records: the writer writes a pax
  `hdrcharset=BINARY` record in the same extended header and writes the
  `path` or `linkpath` value as raw bytes
  (`decision pax-non-utf8 = hdrcharset-binary`). This is the POSIX rule. GNU tar and bsdtar read it.
- Q-49-2, device numbers: the stored `u32` `rdev` uses the form of the
  Linux kernel `new_encode_dev` (the form that FUSE gives). The tar header
  gets `devmajor` and `devminor` from that form. A seed on macOS reads
  `major()` and `minor()` of the host value and stores them in the Linux
  form (`decision rdev = linux-new-encode-dev`).

## Limits

- Version 1 has no extended attributes and no socket entries.
- A writable mount refuses a new name that is not UTF-8 (#555). A tag mount
  and `mount --tar` read such names.
- The page cache of a snapshot object drops the oldest page first (FIFO,
  first in, first out). A lookup in a large snapshot object can thus read a
  page again, for example the dictionary page. On S3 each such read is one
  more GET (#573).
