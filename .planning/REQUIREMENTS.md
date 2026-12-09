# Requirements: SliceFS v2.5 Storage backends

**Defined:** 2026-12-02
**Core Value:** High-ratio data deduplication that works transparently as a real, daily-driver filesystem.
**Milestone goal:** Choose, by a measured comparison of 3 prototypes, one set of traits and data types that lets SliceFS run on more than one kind of storage, then move SliceFS onto it with the local FS backend, and add a reference S3 backend tested against an S3 emulator.

## Owner decisions taken at milestone start (2026-12-02)

- Backends in v2.5: local FS, S3 (reference implementation, tested against an S3 emulator), in-memory fault mock. NVMe 2.0 backend code is postponed, but NVMe 2.0 shapes the design and is scored. The stock KV command set limits are information, not constraints: with computational storage, SliceFS could run its own store logic on the device.
- D1/D2: the write log stays a local journal on each host. On S3, fsync is durable on the host disk; if the host disk is lost, the store rolls back to the last commit.
- D4: the S3 backend is a reference implementation on the AWS SDK for Rust (`aws-sdk-s3`), tested against an S3 emulator in Docker. It is an optional crate, not part of the default daemon build.
- D7 (delegated, "mind performance"): draft weights, frozen in Phase 37: bench numbers 35%, crash semantics 20%, NVMe 2.0 fit 20%, backend fit 15%, code impact 10%. Hard gates: no local bench loss beyond the pre-registered tolerance; NVMe N2 (no host-only assumptions in the contract) and N4 (host fallback and host check of device results).
- D12: prototypes and the bench live in an excluded workspace, `labs/storage-lab/`. The winning traits are written again in the product code, not copied from the lab.

## v2.5 Requirements

### Baseline and pre-registration (BASE)

- [ ] **BASE-01**: The baseline of the unmodified code is recorded before any prototype code: `chunk-bench`, `index-bench`, the Boost mount run, `crash_load`, test wall times and coverage, cold and warm cache, with an A/A noise floor and the host state.
- [x] **BASE-02**: An inventory lists every storage call site outside `PackIo` (each `std::fs` use, by file) and every `MemIo` fault switch with the tests that use it.
- [ ] **BASE-03**: A pre-registration document is frozen before the first prototype measurement (the baseline may run first; the noise rule is written as a procedure that uses its A/A floor): criteria, weights, hard gates, workloads, run counts, noise rule, tie-break, and the remaining owner decisions (D3, D5, D6, D8-D11). A later change is a dated amendment.

### Lab, mocks and conformance (LAB)

- [ ] **LAB-01**: `labs/storage-lab/` is a separate workspace with its own target directory. Its code does not count toward the product coverage floor, and its dependencies are not in the product `Cargo.lock`.
- [ ] **LAB-02**: A fault world holds blob, ref, log and local state with one `crash()`, two crash models (a dirty/durable window, and ack = durable), and S3 faults (412, 409/404, lost response after a successful PUT, abandoned multipart, list page boundary).
- [ ] **LAB-03**: A device mock models NVMe 2.0 computational storage: Subsystem Local Memory, a program table, offload operations (hash verify, decompress, GC scan/filter, batch exists, compaction copy, chunking) with refuse, fail and wrong-result knobs, and host-versus-device byte counters. A second mock models the stock KV command set limits as one possible lower layer.
- [ ] **LAB-04**: A conformance suite of at least 14 properties exists before any prototype: root after objects, torn writes, head CAS race, epoch and replay, GC pin protocol, bounded memory (1 GiB streamed write, 256 MiB read), batch equivalence, removed-object reads, offload equivalence and refusal, fencing.
- [ ] **LAB-05**: A bench driver runs the same workloads (seed of a tree, random reads, GC, commit) on each prototype and backend and reports counts first (syncs, requests by kind, bytes, GC copy bytes, peak RAM), then wall time, with fixed injected latency for S3.
- [ ] **LAB-06**: An S3 emulator lane runs in Docker (VersityGW as main, RustFS as second). A threaded create-if-absent race test gates the choice: exactly one winner.

### Prototypes (PROTO)

- [ ] **PROTO-01**: Prototype A (file-ish: `PackIo` widened) passes the conformance suite on local FS, the S3 emulator and the fault world.
- [ ] **PROTO-02**: Prototype B (immutable blobs + a ref store with compare-and-swap + a log store) passes the conformance suite on the same three backends.
- [ ] **PROTO-03**: Prototype C (a batch object engine that owns placement, index and GC, over B or `PackIo`) passes the conformance suite on the same three backends.
- [ ] **PROTO-04**: Each prototype covers chunk and pack data, the root log / write log role (local journal), and temp and control files (with the stated local-only split), and follows the contract rules R1-R10 (batch calls, no host-only assumptions, fencing epoch, durability barrier, append returns offset, live set in sorted batches, binary keys, host fallback, limits from `info()`).
- [ ] **PROTO-05**: The three prototypes get equal time boxes; lines of code and days spent are recorded.

### Decision (DEC)

- [ ] **DEC-01**: The bench and the NVMe N1-N5 scores are computed for 3 designs x 3 backends with the frozen rule, with no edits to the rule.
- [ ] **DEC-02**: The NVMe 2.0 spec facts used by the scores (KV, Computational Programs, Subsystem Local Memory) are checked again against the ratified texts before the ADR.
- [ ] **DEC-03**: An ADR records the chosen design, the rejected ones with reasons, the owner decisions, and the crash checks not done per backend; a reviewer other than the prototype author reads each prototype; the losing prototypes are archived as tags.

### Integration (INT)

- [x] **INT-01**: The chosen traits are in the product code: `storage` and `storage-engine` (design C), with `SharedDir` as the local backend and `ChunkStore` as a front over the engine. (Amended 2026-12-04, owner: the store format changes to FORMAT 10; punch is removed. Second amendment 2026-12-04, owner: SHA-256 and BLAKE3 stores, `slicefs rehash` and chunk profiles with chunks up to 16 MiB stay supported on the new engine; one hash per store, kept in the format record; peak RSS stays below 512 MiB with 16 MiB chunks.)
- [x] **INT-02**: Pack data moves to engine packs, and the Idx, Run, Manifest and Trust files leave the store, in a sequence of PRs with all tests green. (Amended 2026-12-04, owner.)
- [x] **INT-03**: The fault mock runs the new traits. Each `MemIo` fault switch of the BASE-02 inventory is kept or re-targeted to the engine fault backend, except the 2 punch switches, which are retired with punch; each kept or re-targeted switch has a test that fails when the fault is removed. (Amended 2026-12-04, owner.)
- [x] **INT-04**: A fault mock for the log side exists before the log moves.
- [x] **INT-05**: The write log, segments, head switch, FORMAT header and mount lock go behind the traits (the log as a local journal, FORMAT as the create-once tag `sys/format`), one component per PR; the mount lock becomes the branch writer lease with no exists-then-write race; the crash tests and the Docker kill tests pass. (Amended 2026-12-04, owner.)
- [x] **INT-06**: No backend call runs under `Rank::Store` or a higher lock rank.
- [x] **INT-07**: No trait method or default reads or writes a whole file in RAM; the bounded-memory test runs on every backend.

### Reference S3 backend (S3)

- [x] **S3-01**: A reference S3 backend on `aws-sdk-s3` implements the chosen traits in an optional crate (a cargo feature); the default daemon build has no tokio, TLS or S3 dependencies.
- [x] **S3-02**: The S3 backend passes the conformance suite against the S3 emulator in Docker, on `main` and by hand.
- [x] **S3-03**: Uploads stream in parts with bounded memory; create-if-absent and compare-and-swap use conditional writes; uploads that were never completed are left to a lifecycle rule of the bucket (owner decision, 2026-12-03; before: removed at open).
- [x] **S3-04**: GC on S3 uses the engine collector protocol: it condemns packs, waits for each writer lease, waits `grace`, then deletes; a test parks a writer between a dedup hit and the root publish and no object is lost.

### Composition root (DI)

Phase 42.1, owner decisions 2026-12-07. Design: `docs/design/adr/0002-composition-root.md`.

- [x] **DI-01**: ADR `docs/design/adr/0002-composition-root.md` names the `Config`, `App` and factory types, the TOML keys and the precedence (flag > env > file > default).
- [x] **DI-02**: One `Config` (data only, no IO) is built once in `main` from clap, env and the TOML file; `slicefs --config f.toml mount ...` works; a flag overrides the same key of the file; a bad key or value is an error that names the key.
- [x] **DI-03**: One `App` owns `HostIds`, the lease home inputs, the S3 client cache, the clock, the hasher list and `Tuning`; exactly one function builds an engine `Store`; a grep finds `lease_home =` only in that function.
- [x] **DI-04**: `host::select`, `store_spec::select`, the global `HANDLES` (`store_spec.rs`) and `KNOWN` (`header.rs`) are deleted; `mount::run_mount` takes a typed options struct.
- [x] **DI-05**: A public crate `slicefs` (not `slicefs-cli`) exports `Config::builder()` and `App::new`/`App::builder()` that take a user clock, store backend and `Tuning`; a doc example and an integration test open a store and commit with library calls only; the CLI calls the same API.
- [x] **DI-06**: SOLID holds and is checked in the ADR and in the review of each PR: `Config` does no IO, a new backend/clock/hasher is a new trait impl, each backend passes the conformance suite and each clock a shared test set, commands take small traits, only the composition root names concrete types.
- [x] **DI-07**: Unit tests cover TOML parsing and precedence; at least one lease or GC test uses an `App` with a virtual clock in place of `LeaseTimes`/env; each wiring PR passes `cargo test --workspace`, clippy `-D warnings`, PR CI and a crash run (mode both, 50 rounds); no file format change.

### Quality and close-out (QUAL)

- [x] **QUAL-01**: `cargo test --workspace` passes and clippy is clean at each merge.
- ~~**QUAL-02**: The local bench shows no loss against the BASE-01 baseline beyond the pre-registered tolerance.~~ **Dropped from v2.5** (owner decision, 2026-12-08). The Phase 37 baseline could not be measured on a quiet machine, so there is no baseline to compare with. The baseline is not run again. Speed checks can come back in a later milestone.
- [x] **QUAL-03**: Workspace line coverage stays at or above 95.00% at each merge.
- [x] **QUAL-04**: The dead `BlockStore`/`DedupIndex` traits and the `cas-local` crate are deleted; outside the local backend, local scratch and tests, a grep finds no `std::fs` storage call.
- [x] **QUAL-05**: `docs/design/storage-backends.md` describes the traits, the backends and the NVMe 2.0 path; `store-format.md`, `write-log.md` and `chunk-store.md` match the code.

## Future Requirements

- NVMe 2.0 backend: a FEMU lane (pinned `master` commit, KVM on x86 Linux) for KV and Computational Programs; an SPDK `kvmalloc` lane for KV over NVMe/TCP in Docker; real offload programs.
- A remote write log (store-durable fsync on S3).
- An S3 read cache and read coalescing in the product.
- Several mounts of one store (#92); multi-process GC on S3.
- S3 Express append; runs against real AWS S3, R2 and GCS in CI.

## Out of Scope

| Feature | Reason |
|---------|--------|
| MinIO and LocalStack as test servers | Upstream repositories archived; VersityGW and RustFS pass the create race |
| `s3s-fs` for lock or CAS tests | It admitted 8 of 8 concurrent creates; smoke tests only |
| NVMe backend code and simulator in v2.5 | Owner decision; the simulators need KVM or a kernel module, which OrbStack cannot host |
| Stock NVMe KV limits in the trait | Owner decision; SliceFS can run its own store logic on the device |
| A store format change for tidiness | Only if the ADR picks a design that needs it, in its own PR (D5) |
| mmap, rename, positional write in the required contract | Host-only; optional local capabilities |

## Traceability

| Requirement | Phase | Status |
|-------------|-------|--------|
| BASE-01 | Phase 37 | Pending |
| BASE-02 | Phase 37 | Complete |
| BASE-03 | Phase 37 | Pending |
| LAB-01 | Phase 38 | Pending |
| LAB-02 | Phase 38 | Pending |
| LAB-03 | Phase 38 | Pending |
| LAB-04 | Phase 38 | Pending |
| LAB-05 | Phase 38 | Pending |
| LAB-06 | Phase 38 | Pending |
| PROTO-01 | Phase 39 | Pending |
| PROTO-02 | Phase 39 | Pending |
| PROTO-03 | Phase 39 | Pending |
| PROTO-04 | Phase 39 | Pending |
| PROTO-05 | Phase 39 | Pending |
| DEC-01 | Phase 40 | Pending |
| DEC-02 | Phase 40 | Pending |
| DEC-03 | Phase 40 | Pending |
| INT-01 | Phase 41 | Complete |
| INT-02 | Phase 41 | Complete |
| INT-03 | Phase 41 | Complete |
| INT-04 | Phase 41 | Complete |
| INT-05 | Phase 41 | Complete |
| INT-06 | Phase 41 | Complete |
| INT-07 | Phase 41 | Complete |
| S3-01 | Phase 42 | Complete |
| S3-02 | Phase 42 | Complete |
| S3-03 | Phase 42 | Complete |
| S3-04 | Phase 42 | Complete |
| DI-01 | Phase 42.1 | Complete |
| DI-02 | Phase 42.1 | Complete |
| DI-03 | Phase 42.1 | Complete |
| DI-04 | Phase 42.1 | Complete |
| DI-05 | Phase 42.1 | Complete |
| DI-06 | Phase 42.1 | Complete |
| DI-07 | Phase 42.1 | Complete |
| QUAL-01 | Phase 43 | Complete |
| QUAL-02 | — | Dropped |
| QUAL-03 | Phase 43 | Complete |
| QUAL-04 | Phase 43 | Complete |
| QUAL-05 | Phase 43 | Complete |

QUAL-01 and QUAL-03 hold at each merge of Phases 37-43. They are mapped to Phase 43 and checked on every PR.
INT-06 and INT-07 are mapped to Phase 41, where the engine lands. The same rules hold in Phase 42. Phase 42 "Log, head, FORMAT and mount lock" was folded into Phase 41 on 2026-12-04 (owner decision); INT-04 and INT-05 moved with it.

**Coverage:**
- v2.5 requirements: 40 total
- Mapped to phases: 39
- Dropped: 1 (QUAL-02, owner decision 2026-12-08)
- Unmapped: 0

---
*Requirements defined: 2026-12-02*
*Last updated: 2026-12-09: Phase 43 verified (43-VERIFICATION.md passed); QUAL-01, QUAL-03, QUAL-04 and QUAL-05 complete. QUAL-02 dropped from v2.5 (owner decision 2026-12-08; no quiet-machine baseline)*
