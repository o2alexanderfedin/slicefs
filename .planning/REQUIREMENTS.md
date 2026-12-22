# Requirements: SliceFS v2.8 Branch open at scale, several mounts, user kit

**Defined:** 2026-12-18
**Core Value:** High-ratio data deduplication that works transparently as a real, daily-driver POSIX filesystem

## v2.8 Requirements

### Branch open at scale (#709)

- [x] **BOPEN-01**: `root create` and `mount --branch` on a store with N packs make a number of GETs that does not grow with N. A test compares a store with about 100 packs and a store with about 5,000 packs.
- [x] **BOPEN-02**: A store made by `v2.6.0` or `v2.7.0` (format 11) opens a branch and writes correctly. The fixture-store test in CI still passes. A new object, if any, is optional, and a store without it has a read path.
- [x] **BOPEN-03**: Dedup still works after the change: a write of data that is already in an old pack adds no new chunk.
- [x] **BOPEN-04**: The docs of `--chunk-profile` say that a profile with chunks of 1 MiB or more gives one object for each chunk.
- [x] **BOPEN-05**: A one-entry pack of a large chunk does not take one of the 2 upload slots (`seals_in_flight`), or large chunks get more slots. A first commit with the profile 256/1024/4096 is no longer about 2x slower than with ordinary packs (interleaved A/B measurement). **Partial (owner, 2026-12-19, as READ-01 in v2.7):** 1 thread passes (ratio 0.59 [0.52-0.72]); 4 threads straddle the 1.5 target (6 rounds: 1.40 [1.02-1.73]; the large-chunk time is steady at about 4.1 s, the small-chunk side changes with machine load).

### Bug report kit (#160)

- [x] **RPT-01**: `slicefs report <store>` prints the version and git commit, the OS and kernel, the FUSE library and its version (libfuse or FUSE-T), the store format and flags, the `stats` numbers, and the mount options of a running mount.
- [x] **RPT-02**: The output of `slicefs report` has no file names, no file data and no user paths. A test checks this.
- [x] **RPT-03**: `.github/ISSUE_TEMPLATE/` has a bug report template (it asks for the `slicefs report` output, the steps, and the expected and actual result) and a feature request template.

### User guide (#164)

- [x] **GUIDE-01**: `docs/user/quick-start.md`: create a store, mount, copy files, see the dedup ratio, unmount. Each command was run.
- [x] **GUIDE-02**: `docs/user/commands.md` lists every command and option. A CI check compares it with `--help`.
- [x] **GUIDE-03**: `docs/user/troubleshooting.md`: a mount that does not start, a busy unmount, FUSE-T version problems, a refused store format.
- [x] **GUIDE-04**: `docs/user/reporting-bugs.md`: how to run `slicefs report`, how to get daemon logs, and what not to paste.
- [x] **GUIDE-05**: The README links to the guide, and the guide index (`docs/user/README.md`) lists all pages.

### Several mounts of one store (#92)

- [x] **MULTI-01**: Roots A and B of one store can be mounted at the same time, served by one process. Writes in both are correct, and a file written in both is stored once.
- [x] **MULTI-02**: A commit of root A does not stop writes to root B.
- [x] **MULTI-03**: A GC while both roots are mounted frees nothing that either root uses.
- [x] **MULTI-04**: After a crash with both roots mounted, each root replays its own write log and has its own state.
- [x] **MULTI-05**: A second writable mount of the same root fails with a clear message. A read-only mount of a snapshot runs next to the writable mounts.
- [x] **MULTI-06**: The unmount of one mount point does not affect the others. A signal to the process unmounts all of them cleanly.
- [x] **MULTI-07**: `slicefs root list` shows which roots are mounted, and where.
- [x] **MULTI-08**: `slicefs report` lists each mount of the store process (role, root and run facts) and its mount options, without paths (RPT-02: the report has no user paths, so no mount point).

### Chunk index layout (#110, measurement only)

- [x] **IDX-01**: A script measures the current layout and option 2 (filters and fences read from the mapped run files) at 10M and 100M objects: heap RAM and mapped RAM per object, and hit and miss lookup times with free RAM and under memory pressure. The results go in `docs/design/chunk-store.md`.
- [x] **IDX-02**: The same script measures option 1 (shards by ID range, for example 64): the merge size of one shard and the number of runs that a lookup checks. The results go in the same section.
- [x] **IDX-03**: The same script models the runs and shards as objects of a store (an S3 emulator, with a fixed added latency per request): GETs and time for one lookup batch, and bytes and requests for one merge, at 10M and 100M objects. The results go in the same section and are the input of the store index of Phase 57.

## Future Requirements

- A decision to build one of the #110 options, after the IDX measurements (owner).
- Readahead for cold reads (#657), write path W0 (#654), one pool code path (#688).

## Out of Scope

| Feature | Reason |
|---------|--------|
| Telemetry in `slicefs report` | #160 says no telemetry |
| A prolly tree for the chunk index | The #110 view is no: values are local, random IDs rewrite most leaves, a miss reads a leaf |
| Several processes that write one store (#92 option b) | More failure cases after a crash; option (a), one process per store, is the choice |
| NVMe backend | Postponed by the owner |
| Dogfood runs (#161) | Closed 2026-12-18: real use replaces them |

## Traceability

| Requirement | Phase | Status |
|-------------|-------|--------|
| BOPEN-01 | Phase 57 | Complete |
| BOPEN-02 | Phase 57 | Complete |
| BOPEN-03 | Phase 57 | Complete |
| BOPEN-04 | Phase 57 | Complete |
| BOPEN-05 | Phase 57 | Partial (accepted) |
| RPT-01 | Phase 58 | Complete |
| RPT-02 | Phase 58 | Complete |
| RPT-03 | Phase 58 | Complete |
| GUIDE-01 | Phase 59 | Complete |
| GUIDE-02 | Phase 59 | Complete |
| GUIDE-03 | Phase 59 | Complete |
| GUIDE-04 | Phase 59 | Complete |
| GUIDE-05 | Phase 59 | Complete |
| MULTI-01 | Phase 60 | Complete |
| MULTI-02 | Phase 60 | Complete |
| MULTI-05 | Phase 60 | Complete |
| MULTI-03 | Phase 61 | Complete |
| MULTI-04 | Phase 61 | Complete |
| MULTI-06 | Phase 61 | Complete |
| MULTI-07 | Phase 61 | Complete |
| MULTI-08 | Phase 61 | Complete |
| IDX-01 | Phase 62 | Complete |
| IDX-02 | Phase 62 | Complete |
| IDX-03 | Phase 62 | Complete |

**Coverage:**
- v2.8 requirements: 24 total
- Mapped to phases: 24
- Unmapped: 0

---
*Requirements defined: 2026-12-18*
*Last updated: 2026-12-18 after the roadmap mapped each requirement to one phase*
