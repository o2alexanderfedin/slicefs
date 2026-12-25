This is a patch release (a release with small changes and fixes). The store format does not change. This release reads and writes store format 11, the same format as `v2.9.0`. It reads the stores of `v2.9.0` with no conversion.

### Fixes

- A flush, an `fsync` or a close of a file can no longer lose the data of the file when the store is busy (#830).
- Before this release, the store could be busy when SliceFS wrote the manifest page of a file (the list of the chunks of the file). Then the flush did not give an error. The file got an empty digest (`ZERO`) as its manifest. The first commit after that failed one time, and the next commit kept the empty digest. A later read of the file failed with an I/O error (errno 5), also after the next mount.
- Now a busy store at the manifest page gives the same result as a busy store at a data chunk on the same path. SliceFS never installs the empty digest:
  - A flush, an `fsync` and the flush of a `close` wait and try again. A write waits and tries again. The flusher tries again on its next pass. The file stays dirty until its manifest page is stored.
  - The last release of a file gives an I/O error (errno 5). The file stays dirty in memory, and a later flush, commit or release stores it.
  - A truncate or a size change of a file, and the create of a symbolic link, give an I/O error (errno 5). A busy data chunk on these paths gave the same error before. A symbolic link that fails in this way leaves no entry, so you can create it again.
