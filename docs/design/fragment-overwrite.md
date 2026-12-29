# Overwriting part of an existing file

An offset write (`pwrite`) to an existing file updates a bounded overlay on
the current inode. Reads on the writable branch combine old data with the
dirty ranges even before the last writer closes. An overwrite is not
insertion: bytes outside the written range stay in place. Opening with
`O_TRUNC` or writing beyond EOF has different semantics.

## What gets rewritten

The store does not mutate old content objects in place. Rebase starts
FastCDC at the previous usable cut and computes new cuts through the
modified bytes. Once it reaches an unchanged usable old cut, it can reuse
the remaining chunks and whole manifest nodes by ID. It produces the same
content root as a clean full write of the edited bytes. Re-chunked bytes,
bytes read, and newly stored bytes are three different quantities: a
recomputed chunk may already exist in the store.

There is **no fixed worst-case re-chunking distance**. With periodic nonzero
data, a small edit can shift cuts so resynchronization does not happen before
EOF. Rebase can then read and process much of the tail, and that can affect
close/flush latency, but the implementation does not load the full file into
RAM. A zero run follows a distinct shortcut and is not a substitute for
periodic nonzero data in this benchmark.

## Visibility, crash recovery and snapshots

The writable view can see the overlay immediately. A successful `fsync`
syncs the write log; some edits can still require journal replay after a
crash. It is not a new named snapshot. Keep a tag or pin to retain a previous
committed state: a retained snapshot continues to resolve its old content
objects, while unreferenced objects can later be reclaimed by GC. Do not
treat an unretained ancestor as a permanent backup.

## Bounded regression and investigation

The component tests in `crates/chunk-store/src/file.rs` cover a small splice
with reuse and a periodic tail with poor resynchronization. The separate
`fragment_overwrite_tests` fixture goes through the file handlers on an
8 MiB file, compares reads before and after the writer closes, and checks that
the final manifest equals a clean full write. It reports re-chunked bytes
without requiring future implementations to remain slow.

```shell
cargo test -p slicefs-cli --test fragment_overwrite_tests -- --nocapture
```
