This is a patch release (a release with small changes and fixes). The store format does not change. This release reads and writes store format 11, the same format as `v2.9.0`. It reads the stores of `v2.9.0` with no conversion.

### Fixes

- An unmount on a busy store can no longer lose written data (#846).
- Before this release, the unmount stored each file that was still open or still dirty (for example, a file whose release failed on a busy store). When the store was busy, the store of the file failed, and SliceFS wrote only a line on stderr. Then SliceFS made the final commit. That commit covered the write log, so the next mount did not replay the bytes of the file. Thus the bytes were lost. This applied to bytes that a write returned. It also applied to bytes in a changed part of an existing file after an `fsync` that returned 0. After the next mount, a read of the file could fail with an I/O error (errno 5). The mount exited with code 0.
- Now, when the unmount cannot store a file, it makes no final commit. It writes out the write log and syncs it. It writes that the next mount replays the write log, and it exits with code 1. The next mount replays the log, and the data is there.
- The replay of the write log can no longer drop a truncate on a busy store (#847).
- Before this release, the replay at the mount start opened a file with `O_TRUNC` for each truncate in the log. This open puts the empty manifest page of the file. When the store was busy, the open failed, and the replay counted the truncate as a skipped record. The later writes of the log then went on the old bytes. The replay ended with success, and its commit covered the write log. Thus the file kept its old size and the old bytes after the new data.
- Now a truncate that does not replay stops the replay, as a failed release does since #792. The mount start fails, the write log stays, and the next mount replays it. A truncate of a file that is gone is still a skipped record.
- A flush, an `fsync` or a close of a file can no longer lose the data of the file when the store is busy (#830).
- Before this release, the store could be busy when SliceFS wrote the manifest page of a file (the list of the chunks of the file). Then the flush did not give an error. The file got an empty digest (`ZERO`) as its manifest. The first commit after that failed one time, and the next commit kept the empty digest. A later read of the file failed with an I/O error (errno 5), also after the next mount.
- Now a busy store at the manifest page gives the same result as a busy store at a data chunk on the same path. SliceFS never installs the empty digest:
  - A flush, an `fsync` and the flush of a `close` wait and try again. A write waits and tries again. The flusher tries again on its next pass. The file stays dirty until its manifest page is stored.
  - The last release of a file gives an I/O error (errno 5). The file stays dirty in memory, and a later flush, commit or release stores it.
  - A truncate or a size change of a file, and the create of a symbolic link, give an I/O error (errno 5). A busy data chunk on these paths gave the same error before. A symbolic link that fails in this way leaves no entry, so you can create it again.

### Changes for programs that embed SliceFS

- The field `Tuning::slot_wait` is removed, with no alias. A program that embeds SliceFS and sets this field must rename it to `Tuning::slot_stall`. The value also changes its function:
  - Before, it was a fixed wait for a free upload slot (default 10 s).
  - Now it is a time with no store progress, that is, a time in which no pack upload of the store ends. The default is 60 s.

  A put that needs a free upload slot waits while pack uploads end. The put gives `Busy` only when no pack upload ends for this time. When the program keeps the default value of `Tuning::slot_stall`, the store of a slicefs `App` takes the value of the key `mount.stall_limit`. A mount now refuses a `Tuning::slot_stall` of 0 or of more than 66 s (the largest `mount.stall_limit`). A store that a program opens with no mount (for example, for a seed) keeps such a value. But a put on such a store refuses 0.
