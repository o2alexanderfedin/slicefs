# Requirements: DedupFS (SliceFS)

**Defined:** 2026-12-09
**Milestone:** v2.6 Correctness, test quality and release publishing
**Core Value:** High-ratio data deduplication that works transparently as a real, daily-driver POSIX filesystem

## v2.6 Requirements

### Engine correctness (CORR)

- [x] **CORR-01**: A fork or an adopt (`open_branch_from`, `publish_from`) never loses a pack to the collector. A fork test stops the collector at each of the 5 race points of #325, and each later read of the new branch or tag returns the data, never `Corrupt`. (#325)
- [x] **CORR-02**: A read-only mount of an `ro_compat` store writes a hold lease (a lease only, never data), so collectors on all machines respect it (owner, 2026-12-09: option 1 of #356; `ro_compat` then allows lease writes, a one-way format decision). A test with a collector on a second host shows no read error on the mount. (#356)
- [x] **CORR-03**: The worker pool has a real upper bound below the 200 s submit and drain limits: `wait_step`, the busy-store retries, `flush_wal` and the commit gate read lock all have bounds whose sum is below the limit. A daemon on a slow disk that still makes progress does not abort. (#174, warning 1)
- [x] **CORR-04**: A busy-store retry does not hold a worker thread while it waits. With `--workers 1`, the mount still answers other requests while one write waits on a busy store. (#174, warning 2)
- [x] **CORR-05**: The Linux job of `ci.yml` has a job-level `timeout-minutes`, and the #174 info items are fixed or closed with a reason. (#174, warning 3 and info)
- [x] **CORR-06**: A crashed machine remounts its own branch with no 15-minute wait. The Phase 41 fix is checked again by a test on `develop`, and #313 is closed with the evidence. (#313)

### Virtual time and test quality (VT)

- [x] **VT-01**: Each wait and each time read in `slicefs` and `storage-engine` goes through the injected `Clock`. No `std::thread::sleep` and no `Instant::now` stay in their `src`, except a listed few with a reason. A manual test clock wakes sleepers when a test advances it. (#390)
- [ ] **VT-02**: `storage-s3` tests use `tokio::time::pause()` and `advance()` in place of real sleeps. (#390) Moved to next milestone (#632, #451, #466).
- [ ] **VT-03**: The tests in the #390 table run on the manual clock in process through `App`. A test stays on real time only when real processes, signals or a FUSE mount are its point, and then it waits for an event, not for a fixed time. (#390) Moved to next milestone (#632, #451, #466).
- [x] **VT-04**: An in-process crash suite runs two `App` hosts on one store with a shared virtual clock, stops host A at a random point by a fault hook, lets host B take over, recover and run GC, and checks the data against the `crash_load` model. Each round has a seed and takes seconds; CI runs many seeds on each PR. (#388)
- [x] **VT-05**: When VT-04 is in CI, the gate rule of #388 applies: the in-process suite runs in `ci.yml` on every PR, so lease, GC, journal, commit, shutdown, store-wiring and mount PRs run it as part of `gh pr checks`. `crash.yml` (both, 50 rounds) is optional before a merge (owner decision 2026-12-10); a green `crash.yml` run on `develop` is needed before each release. (#388)
- [x] **VT-06**: No test checks one wall-clock sample against a tight limit. The 6 tests named in #332 use the virtual clock, counts or ratios over many runs, or a margin that a loaded runner meets (with the strict form `#[ignore]`d). 10 CI runs in a row on `develop` show none of them red. (#332)

### GC policy and index memory (ARCH)

- [x] **ARCH-01**: The GC policy is a service of `App`: a `Collector` trait that gets only the engine's safe collect step, `AppBuilder::collector(...)`, a default with today's behavior, and a `NoCollector`. The mount's collector thread and `slicefs gc` use it; nothing calls `crate::collector` directly. Contract tests for each implementation and a mount test with `NoCollector`. (#389)
- [x] **ARCH-02**: The chunk index RAM does not grow with the object count: a memory test at two store sizes shows the same peak within a fixed margin, and `benchmarks/index-bench` lookups are not slower than an agreed margin. (#227)
- [x] **ARCH-03**: A note in `docs/research/` gives the measurements and a yes/no/later decision for each of the 3 sharding items of #230 (index shards, parallel GC walk, shards across nodes). (#230)

### Remote object-store layout (OBJ)

- [x] **OBJ-01**: Files smaller than the minimum chunk size go into immutable packs of about 8 MiB on the remote store, one zstd frame per entry, pack key = BLAKE3 of the pack. A chunk of at least `large_object_min` (default 1 MiB) keeps one object (a one-entry pack); smaller chunks go into packs. Every object is written with `If-None-Match: *`. (#281)
- [x] **OBJ-02**: A seed, a tag and an explicit snapshot (`slicefs root commit --snapshot`) each have one metadata object with all tree nodes of the commit and a location table `blake3 → (pack, offset, length)`. A timed branch commit writes only its changed nodes, into packs by object kind. The tree stays content-addressed, so a diff between snapshots still works. (#281)
- [x] **OBJ-03**: A small file that is already in a recent snapshot's location table is not packed again. The map is advisory: a missing entry stores a duplicate, never wrong bytes. (#281)
- [x] **OBJ-04**: `seed` can write into an existing store as a new root and commit, and chunks files in parallel. (#281)
- [x] **OBJ-05**: A read-only mount of one fixed commit from a remote store reads its metadata with one GET, takes no store lock, and uses kernel caching with no expiry. (#281)
- [x] **OBJ-06**: A name can be given when a root is created or only at commit. (#281)
- [x] **OBJ-07**: A `.tar` view of a snapshot gives the same bytes every time: an imported tar keeps its original headers, padding and end blocks; a tree from a directory uses a canonical tar writer. (#281)
- [x] **OBJ-08**: The pack retention rule (open question of #281) is decided and written down before OBJ-01 ships. Decided 2026-12-11: O1 Freeze. A pack stays whole while a kept snapshot names it; the collector never moves or rewrites it. (#281)

### Release publishing (REL)

- [x] **REL-01**: Release binaries: a macOS universal binary (#179), static musl Linux binaries for x86_64 and aarch64 (#180), glibc Linux binaries for x86_64 and aarch64 with the minimum glibc stated (#181).
- [x] **REL-02**: Each archive has the binary, README, shell completions and a man page (#190); `SHA256SUMS` covers all files (#182).
- [x] **REL-03**: Release gates: the version check tag = `Cargo.toml` = `slicefs --version` (#184), `cargo audit` fails on a known advisory (#187), and the shipped binaries are tested, with a Linux mount smoke test of the release binary (#183).
- [x] **REL-04**: Reports and supply chain: `safety-reports-vX.Y.Z.tar.gz` and `SAFETY-REPORT.md` (#186), a CycloneDX SBOM (#188), build provenance attestations (#189).
- [x] **REL-05**: The release is created as a draft, all files are uploaded, then it is published; the release notes give changes, store format and runtime needs (#185), with benchmark results (#195).
- [x] **REL-06**: Distribution: a Homebrew tap (#192), `.deb` and `.rpm` packages (#193), a Docker image (#194). The Homebrew formula is in the slicefs repository itself (owner, 2026-12-13); a user taps it with the full repository URL. The macOS binary ships unsigned, and the release notes give the `xattr -d com.apple.quarantine` command.
- [x] **REL-07**: At the end of the milestone a real release is tagged and published from `main` through `release.yml` (owner, 2026-12-09). #178 is closed (#191 is moved out of it and stays open until 2027-11-18), and Product-readiness #162 and #163 are closed as duplicates.

### Docs (DOCF)

- [x] **DOCF-01**: Every stale line of #398 is fixed, and `python3 -I scripts/docs-check.py pages` passes. (#398)

## Future Requirements

- macOS signing and notarization (#191): deferred by the owner until 2027-11-18 (decided 2026-12-09). It needs an Apple Developer ID certificate and a notarization login.
- Global dedup index of immutable files (#281 open question): only if measurements show that trees share much data.
- Build the sharding items of #230 at their triggers (index RAM, GC time, multi-node work).

## Out of Scope

| Item | Reason |
|------|--------|
| Sharding pack files by ID | #230: it breaks write-order locality; only maps get shards |
| crates.io publish | The build uses the patched `vendor/fuser` path dependency |
| NVMe 2.0 backend, remote write log, S3 read cache, several mounts of one store (#92) | Later milestones (see PROJECT.md) |

## Traceability

| Requirement | Phase | Status |
|-------------|-------|--------|
| CORR-01 | Phase 44 | Complete |
| CORR-02 | Phase 44 | Complete |
| CORR-03 | Phase 44 | Complete |
| CORR-04 | Phase 44 | Complete |
| CORR-05 | Phase 44 | Complete |
| CORR-06 | Phase 44 | Complete |
| VT-01 | Phase 45 | Complete |
| VT-02 | Phase 45 | Moved to next milestone (#632) |
| VT-03 | Phase 45 | Moved to next milestone (#451, #466) |
| VT-04 | Phase 46 | Complete |
| VT-05 | Phase 46 | Complete |
| VT-06 | Phase 46 | Complete |
| ARCH-01 | Phase 47 | Complete |
| ARCH-02 | Phase 47 | Complete |
| ARCH-03 | Phase 47 | Complete |
| OBJ-01 | Phase 48 | Complete |
| OBJ-02 | Phase 48 | Complete |
| OBJ-03 | Phase 48 | Complete |
| OBJ-04 | Phase 49 | Complete |
| OBJ-05 | Phase 49 | Complete |
| OBJ-06 | Phase 49 | Complete |
| OBJ-07 | Phase 49 | Complete |
| OBJ-08 | Phase 48 | Complete |
| REL-01 | Phase 50 | Complete |
| REL-02 | Phase 50 | Complete |
| REL-03 | Phase 50 | Complete |
| REL-04 | Phase 50 | Complete |
| REL-05 | Phase 50 | Complete |
| REL-06 | Phase 51 | Complete |
| REL-07 | Phase 51 | Complete |
| DOCF-01 | Phase 50 | Complete |

**Coverage:**
- v2.6 requirements: 31 total
- Mapped to phases: 31 of 31
- Unmapped: 0
- Complete: 29 of 31. VT-02 and VT-03 are moved to the next milestone (owner, 2026-12-15: no override; #632, #451, #466).

---
*Requirements defined: 2026-12-09*
*Last updated: 2026-12-15 at the v2.6 close; 29 of 31 complete, VT-02 and VT-03 moved to the next milestone*
