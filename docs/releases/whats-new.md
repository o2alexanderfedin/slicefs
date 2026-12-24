This is a patch release (a release with small changes and fixes). The store format does not change. This release reads and writes store format 11, the same format as `v2.9.0`. It reads the stores of `v2.9.0` with no conversion.

### Fixes

- A flush, an `fsync` or a close of a file can no longer lose the data of the file when the store is busy (#830).
- Before this release, the store could be busy when SliceFS wrote the manifest page of a file (the list of the chunks of the file). Then the flush did not give an error. The file got an empty digest (`ZERO`) as its manifest. The first commit after that failed one time, and the next commit kept the empty digest. A later read of the file failed with an I/O error (errno 5), also after the next mount.
- Now a busy store at the manifest page gives the same result as a busy store at a data chunk: the flush waits and tries again, the writer of the file waits, and the flusher tries again on its next pass. The file stays dirty until its manifest page is stored. SliceFS never installs the empty digest.
