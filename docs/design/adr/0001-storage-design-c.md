# ADR 0001: SliceFS uses storage design C

- Date: 2026-12-03
- Decided by: the owner ("C now")
- Status: accepted. The move into SliceFS is complete. The mount runs on the
  engine, with the directory backend and the S3 backend.

## The decision

SliceFS will use design C: an engine that stores objects in batches and decides
where they go, how to find them and when to delete them.

The engine uses four small parts. Each kind of storage supplies its own version:

| Part | What it holds |
|---|---|
| `Packs` | the data files |
| `Roots` | a few small values, each changed with compare and swap |
| `Journal` | the change log, always on the local disk |
| `Scratch` | temporary files, which may be lost |

## What this replaces

The plan was: freeze the scoring rules (PREREG.md), measure everything, compute
a score, then choose. The owner chose C earlier than that. So:

- PREREG.md was never frozen, and no score was computed.
- The numbers behind this choice are quick ones: one Mac, local disk, five runs
  (39-QUICK-SPEED.md).
- The NVMe scores (N1 to N5) were not computed, and the NVMe facts were not
  checked again (DEC-02).
- The baseline of the old code is still needed, to show that C is not slower
  than SliceFS is today (QUAL-02).

## Why not the others

- **A (files):** its speed is about the same as C. But one damaged file can stop
  the store from opening, and a log with its end cut off loses saved changes with
  no error.
- **B (blobs, refs, log):** it was about 6 times slower to write many files and
  about 4 times slower to clean up than C. A missing data file reads as "does not
  exist", not as damage.

## What C costs

- It saved small changes about 8% slower than A. The cause is not known.
- Peak memory in one small S3 test was 70.3 MB. The limit was 67.1 MB.

## Not checked yet

- Speed on S3, on Linux, with a cold cache, and against today's SliceFS.
- The whole S3 test suite, the 1 GiB memory test, real power loss and a real S3
  service.
- The state of the known problems of C is in 39-FIX2-RESULTS.md and
  39-FIX3-C.md.
