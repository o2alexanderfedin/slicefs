# Requirements: SliceFS v2.9

**Defined:** 2026-12-22
**Core Value:** see `.planning/PROJECT.md`
**Owner decisions (2026-12-22):** yes to the gc exit code, yes to a time limit for each unmount at the first signal, yes to the release of v2.8 through `release.yml`. The two fixes come before the release.

## v2.9 Requirements

### GC exit code

- [x] **GCX-01**: When the store-index step of `slicefs gc` fails, the command exits with code 3 (owner decision 2026-12-22: a code of its own, so scripts can tell it from code 1, data damage). The output still says what the GC freed and which step failed. With `--json`, the error object `{"error": "..."}` names the failed step (`slicefs gc` has no JSON report body).
- [x] **GCX-02**: The index step of the GC inside a mount (the background collector) does not change: a failed step does not stop the mount, and the next round tries again (it prints no line today; a log line is out of scope). Only the `slicefs gc` command changes its exit code.
- [x] **GCX-03**: The user docs (`docs/user`) say which exit codes `slicefs gc` has, and that the next GC tries the index step again.

### Unmount time limit at the first signal

- [x] **SIGU-01**: At the first stop signal (SIGTERM, SIGINT or SIGHUP), each unmount of the store process has a time limit. When the limit is over, the process stops the FUSE session of that mount and goes on with the other mounts.
- [x] **SIGU-02**: The process writes one line for each mount that did not unmount in time, with its mount point. It still does the final commit of each root whose session ended.
- [x] **SIGU-03**: The limit comes from the composition root (config, injectable) and the tests use virtual time. A second signal still ends the process at once.

### Release v2.8.0

- [x] **REL-01**: The workspace version is 2.8.0, and `docs/releases/whats-new.md` describes the changes since v2.7.0, with GCX and SIGU.
- [x] **REL-02**: `develop` is merged into `main` through a PR with green checks, and `release.yml` on `main` publishes `v2.8.0` (binaries, image, SBOM, notes). Tag ruleset 29175082 stays disabled.
- [x] **REL-03**: The Homebrew formula and the README release lines name v2.8.0, through a PR after the release.
- [x] **REL-04**: The slicecache session is told that `v2.8.0` has #716, #719 and the v2.8 API changes.

### LRU snapshot page cache (#573, added 2026-12-22)

- [x] **SNAPC-01**: The page cache of `SnapFile` (crates/storage-engine/src/snap_file.rs) drops the least recently used page; a hit makes a page recent. The cache keeps its page limit.
- [x] **SNAPC-02**: A test counts the backend reads and shows that an often-used page (the dictionary page) is not read again while lookups use it, in the 4-page cache case of plan 49-16.

## Out of Scope

| Feature | Reason |
|---------|--------|
| Performance issues (#657, #654, #713, #717 and others) other than #573 | Not in this milestone; candidates for the next one |
| v2.8 follow-ups #751, #745 and the flakes | Kept as issues; not needed for the release |
| A non-zero exit of the background collector | GCX-02: the mount must keep running |

## Traceability

| Requirement | Phase | Status |
|-------------|-------|--------|
| GCX-01 | Phase 63 | Complete |
| GCX-02 | Phase 63 | Complete |
| GCX-03 | Phase 63 | Complete |
| SIGU-01 | Phase 64 | Complete |
| SIGU-02 | Phase 64 | Complete |
| SIGU-03 | Phase 64 | Complete |
| REL-01 | Phase 65 | Complete |
| REL-02 | Phase 65 | Complete |
| REL-03 | Phase 65 | Complete |
| REL-04 | Phase 65 | Complete |
| SNAPC-01 | Phase 66 | Complete |
| SNAPC-02 | Phase 66 | Complete |

**Coverage:**
- v2.9 requirements: 12 total
- Mapped to phases: 12
- Unmapped: 0 ✓

---
*Requirements defined: 2026-12-22*
