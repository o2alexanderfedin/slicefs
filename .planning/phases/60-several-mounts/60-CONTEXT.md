# Phase 60 context: owner decisions (2026-12-20)

These decisions answer the one-way doors in 60-RESEARCH.md. They are locked.

- D1 Store process: the first `slicefs mount` of a store becomes the store process. A later `mount` of another root sends a request to it and stays in the foreground until its own mount ends. The first process lives until the last mount of the store ends. A single-root mount and a program that embeds SliceFS keep their behaviour.
- D2 Control protocol: a new request `Op::Mount` under the current ctl schema 1 (no bump). An older running release answers "cannot parse"; the new client then says that the running store process is an older release. New local-only files `ctl/mount-<id>.lock` and `ctl/mount-<id>.end`. Nothing new goes into the shared store; format 11 does not change.
- D3 Options: options of one root are the root or ref, `--read-only` and the mount point. Options of the whole store (`--local-dir`, `--gc-interval`, pools, the config file) are fixed by the first mount. A joining mount that gives a different value for an option of the whole store is refused; the message names the option, the value of the running process and the new value.
- D4 Edge cases:
  - (a) `root commit` with no ref while several roots are mounted is refused and asks for the ref.
  - (b) Read-only tag and pin mounts count toward the interim guard "no GC while more than one root is mounted".
  - (c) "Stored once" (MULTI-01) means stored once after the data of A is durable. A file only in the memory of A can still be stored twice; a later GC removes the copy.
  - (d) A second writable mount of the same root gets a new message that names the mount point where that root is already mounted.
