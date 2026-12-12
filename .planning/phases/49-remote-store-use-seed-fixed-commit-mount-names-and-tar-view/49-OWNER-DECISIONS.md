# Phase 49: owner decisions (2026-12-12)

The owner answered the one-way questions of 49-RESEARCH.md ("Decisions for the owner").

| Id | Topic | Decision |
|----|-------|----------|
| D-1, D-2 | Tar view storage | Opt-in second manifest, made at seed or import: the tar header blocks plus the existing chunk ids, so no file data is stored twice. The commit object gets an optional link to it, and the collector follows the link. This joins format 11 (format 11 is not released), with no new format number. |
| D-3 | Canonical tar writer v1 | POSIX ustar, with a pax header only when a value does not fit. Entries in byte order of names. Numeric owners with empty owner names. No atime or ctime. mtime in whole seconds. Two zero end blocks, no record padding. |
| D-4 | Seed facts | Never follow symlinks. Store hard links as links. Store directory mtime. **Keep non-UTF-8 names** as raw bytes (pax path when needed); do not refuse them. (Owner changed this item from the recommendation.) |
| D-5 | Tar import | The view keeps every input byte. In the tree, the last entry of a path wins. An absolute path, `..`, or a hard link to an unknown path makes the import fail. |
| D-6 | Names | A name given at commit is a named tag (no format change). A name that exists already is success only when the tree is the same. |
| D-7 | "One GET" | Exactly one GET of the snapshot object and no pack-table read. The tag record read counts separately. |
| D-8 | Pack list (#515) | A snapshot commit keeps only the snapshot name in its record; the pack list stays in the snapshot object. Part of format 11. |
| D-9 | Dedup of a seed into a store with data | A miss looks up the location tables of the named base snapshots. |

Decision lines for #281 and docs/design/store-format.md:

```
decision tar-view = opt-in-manifest-format-11
decision tar-writer = ustar-pax-overflow-v1
decision seed-non-utf8 = keep-raw
decision names = tags
decision one-get = snapshot-object
decision snapshot-pack-list = in-snapshot-object
decision seed-dedup = base-snapshot-lookup
```

## Added 2026-12-12: D-10, #515 for all commits

D-10: the owner chose to fix #515 for all commits (not the 64 MiB stopgap). No commit record holds an inline pack list. A timed branch commit names a paged, content-addressed pack-list object; consecutive commits share unchanged pages. A snapshot commit uses its snapshot object (D-8). This joins format 11. One-entry packs for objects of 1 MiB or more stay.

```
decision commit-pack-list = paged-object-all-commits
```

## Added 2026-12-12: answers to the planner questions (coordinator, reversible until the format freeze)

These choices are reversible until the format freeze, so the coordinator decided them and reported them to the owner. The owner can change them before the task that uses them runs.

- Q-49-1 (non-UTF-8 bytes in pax records, 49-02 Task 3): write a pax `hdrcharset=BINARY` record in the same extended header, and write the `path` or `linkpath` value as raw bytes. This is the POSIX rule; GNU tar and bsdtar read it.
- Q-49-2 (device numbers, 49-08 Task 3 and 49-11 Task 3): the stored u32 `rdev` uses the Linux kernel `new_encode_dev` form (the form that FUSE gives). The tar header gets devmajor and devminor from that form. A seed on macOS reads `major()` and `minor()` of the host value and stores them in the Linux form.
- Q-49-3 (may #515 close while other holders stay O(packs) or O(objects)): yes. #515 is about the pack list in the commit record. 49-13 files one new issue for the collector's list of all stored packs, its place index, and the plain reader's object index with its pack slot table, and keeps "Fixes #515".

```
decision pax-non-utf8 = hdrcharset-binary
decision rdev = linux-new-encode-dev
decision issue-515-scope = commit-pack-list-only
```
