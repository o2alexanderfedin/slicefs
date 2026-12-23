This is a patch release (a release with small changes and fixes). The store format does not change. This release reads and writes store format 11, the same format as `v2.8.0`. It reads the stores of `v2.8.0` with no conversion.

### Fixes

- A replay of the write log can no longer lose file data when the store is busy (#792).
- A mount replays its write log when it starts after a crash. Before this release, the last release of a file in the replay could fail when the store was busy. The replay did not stop. The mount then marked the write log as done and made a commit with no data of that file. A later read of the file failed with an I/O error (errno 5).
- Now a failed release stops the replay. The mount keeps the write log, makes no commit and does not start. The message names the inode and the error. Start the mount again: the next replay writes all the data of the file.
- A failed release in a truncate step of the replay now also stops the replay.
