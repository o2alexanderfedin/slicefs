This is a patch release (a release with small changes and fixes). The store format does not change. This release reads and writes store format 11, the same format as `v2.8.1`. It reads the stores of `v2.8.0` and `v2.8.1` with no conversion.

### Fixes

- After one failed upload of a pack, the commits of a mount no longer fail until the next start (#811).
- A writer uploads the pack of a large chunk (1 MiB or more) on a thread of its own. Before this release, when such an upload failed (for example, the disk was full), each later write gave the same error. A commit writes its metadata before it makes the packs durable. Thus each later commit failed, also after the disk had space again. Only a new start of the mount stopped this.
- Now the next write or commit gives the error one time. The pack stays in memory, and the next commit uploads it again. A commit still returns only when each earlier write is durable.
