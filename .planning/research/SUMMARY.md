# Project Research Summary

**Project:** SliceFS, milestone v2.5 "Storage backends"
**Domain:** Storage-backend abstraction for a crash-safe, content-addressed dedup FUSE file system in Rust
**Researched:** 2026-12-02
**Confidence:** MEDIUM overall (HIGH on current code, crate versions and S3 server probes; MEDIUM on the three designs, which are untested proposals; LOW on NVMe CP/SLM/KV wire details)

## Executive Summary

SliceFS already has one storage seam, `PackIo` in `crates/chunk-store`, and it covers only about half of the storage I/O. The other half is raw `std::fs`: write-log segments, the atomic head switch, the mount lock, the FORMAT header, the `ctl/` spool, GC request files, and temp files. The fault mock `MemIo` models `PackIo` only, so the log and head have no in-process fault injection today. Mature systems with an object-store backend (restic, kopia, git refdb, Delta, SlateDB, ZeroFS) all do the same three things. They use object-level verbs (put-once, ranged get, list, delete). They keep mutable pointers in a small, separate, compare-and-swap place. They use a few capability flags, not a matrix. None of them puts positional write, mmap or rename in the portable interface.

Recommended approach: build a comparison harness before any prototype, then three prototypes that differ in where the line between SliceFS and the backend is drawn. A is file-ish (widen `PackIo`). B is blob + ref (CAS) + log. C is a batch `ObjectEngine` that owns placement. The harness is a lab outside the product workspace, with one facade, a shared conformance suite, a fault world with one `crash()`, and counts-first bench metrics. The bench scoring rule is pre-registered, as in v2.3 Phase 25. The research hypothesis, which the prototypes must be able to disprove, is that **C in batch form over B** is the only stack whose contract can live on a device, and that B alone is the smallest local change. A scores lowest on NVMe fit because its contract is POSIX-shaped. The NVMe 2.0 criterion therefore decides between B alone and C over B. Weight it at 20% with knock-outs on N2 (no host-only assumptions) and N4 (fallback and verification).

Main risks, in order: (1) a comparison that is biased by unequal effort, late criteria or noisy benches; (2) hidden whole-file reads and POSIX semantics (removed-but-readable files, rename, `sync_dir`) leaking into the trait; (3) wrong crash ordering ("root published before data is durable") on backends whose ack is already durable; (4) GC on object stores, which have no punch and where the touched-set protocol is in-process only; (5) a big-bang migration. Mitigations: pre-register criteria and gates, write the conformance suite first, use a mock with selectable ack models, keep the write log, `ctl/`, locks and scratch local-only in v2.5, and migrate in strangler steps, one PR each with the full suite green and the baseline checked.

## Key Findings

### Recommended Stack (see STACK.md)

S3 stays lab-only in v2.5. It must not add tokio, TLS or an async runtime to the default daemon build.

**Core technologies:**
- `object_store` 0.14.2 (feature `aws` only): S3 client shared by all three prototypes. It was the only candidate where conditional PUT (`PutMode::Create` and `Update`), ranged GET, multipart and retry were all checked in the published source. One client for all three keeps client choice out of the comparison.
- Private multi-thread `tokio` runtime inside the S3 backend, with `rt.block_on` from plain `std::thread` workers. It must be multi-thread, because a current-thread runtime does not drive IO under `Handle::block_on`. Never call a backend method from inside a runtime task. Local FS never builds the runtime.
- VersityGW 1.11.0 (posix mode, no `--sidecar`) as the main local S3 test server. RustFS 1.0.7 is the second one. Both gave exactly one winner in the concurrent create race with a 40 MB body.
- `s3s-fs` 0.17.0 only for fast API smoke tests. It admitted 8 of 8 concurrent creates, so it must never back lock or CAS tests.
- Do not use MinIO or LocalStack (both upstream repos archived), `rusoto`, `aws-sdk-s3` in the default build, or `sled`/`fjall`/`redb` as a "KV emulation".
- No new crate for local FS, the mock or NVMe. `opendal` is reference reading only: copy the idea of its capability flags.
- NVMe tooling is design input only. FEMU on `master` (pinned by commit; it has KV, Computational Programs and Subsystem Local Memory with eBPF) needs KVM and cannot run in OrbStack. NVMeVirt has no CP/SLM and non-standard KV opcodes. SPDK `kvmalloc` runs in Docker, for KV only. The v2.5 NVMe proof is an in-process device mock.

**Critical version/CI facts:** `object_store` needs MSRV 1.85 and the repo is on 1.100, so this is fine. `aws-lc-rs` needs a C compiler in the Docker image, with `ring` as the fallback. The S3 lane runs on `main` and by hand. PRs run only the fast in-process fault-mock lane (the repo's short-wait rule).

### Expected Features (see FEATURES.md)

**Must have (table stakes; the abstraction must express them):**
- Immutable put with create-if-absent, durable on return, with streamed parts and no whole file in RAM.
- Atomic publish of one small mutable pointer with an expected-old opaque `Version` token (head, MANIFEST, TRUST, FORMAT).
- Ranged read plus length without a read, and list with a cursor (order never assumed; fixed-width hex names, sorted client-side).
- Idempotent delete.
- Durable log append with an explicit ack rule ("durable before visible"). On S3 the portable form is seal-as-object per group commit, because there is no append outside Express directory buckets.
- An active-pack path that works with an unsealed, growing object (append + seal; positional writes stay a local extension).
- Single-writer fence token. Today `mount_lock` is a racy exists-then-write.
- Capability query that drives GC (punch vs rewrite) and lookups (mmap vs `read_at`).
- Error kinds: NotFound, AlreadyExists, PreconditionFailed, Unsupported, Transient, Ambiguous, Permanent.
- Coarse, batchable verbs (`exists_many`, `get_ranges`, `delete_many`). Cost is per request on S3 and per command on a device.
- Host-only mechanisms (mmap, rename, host locks, positional write, directory sync, punch) are optional capabilities and never in the required contract.
- Optional compute pushdown with a host fallback and a sampled host re-check.
- A fault mock that runs the same trait, with two selectable crash models (dirty/durable window, and ack = durable) and S3 faults (412, 409/404, abandoned multipart, lost response, list page boundary).

**Should have (differentiators):**
- Capability-driven behavior instead of backend `if`s (extend `can_punch`, restic `HasAtomicReplace`).
- Opaque version token that also lays the ground for #92.
- Streaming upload with bounded memory (multipart, 5 MiB parts, 10,000-part cap, so part size must be derived from pack size).
- Read coalescing for object stores. Every S3 bench is unfair without it, although it is not a trait verb.
- A backend-independent crash oracle.
- Typed object kinds with a cacheable flag.

**Defer (not v2.5):**
- The NVMe backend and real offload programs.
- S3 Express append.
- Hot/cold tiers and warm-up.
- Several mounts (#92).
- A real-endpoint run for R2, GCS and MinIO.
- A remote write log.

**Anti-features (kept out of the portable trait):** mmap, rename, `write_at`/`set_len` on a live object, S3 words (ETag, multipart) in the trait, read-modify-write fake append, reliance on list order, clock-only leases, whole-object `read()` of big objects, correctness that depends on a pushdown result, stock-KV limits written into the trait.

### Architecture Approach (see ARCHITECTURE.md)

All three designs are sync and object-safe. They stream parts and never take whole packs as `&[u8]`. They share one error type with kinds including `Ambiguous` and `CasConflict`. The designs stack: C over B over A, because `ChunkStore` already runs over any `PackIo`. The three prototypes need not be three full vertical stacks. Build `FilesOverBlobs` once as the shared S3 path for A and for C-on-A, and give B its own cheaper path.

Rules R1 to R10 apply to every design. They are batch calls, self-contained request and response, no host-only assumptions, an `Epoch` fencing token on mutating calls, durability by `barrier`, `append -> offset` with the backend choosing the offset, the live set as ascending id batches, structured binary keys, a host fallback for every offloadable op, and limits from `info()`.

**Major components:**
1. Facade (`Session`, `Candidate`, `World`) in a lab outside the product workspace. It is the comparison surface only and must never become the product trait.
2. `FaultWorld` is one in-memory world (blob + ref + log + local) with one `crash()`, extending the `MemIo` model. Two small mocks sit on top: `DeviceMock` (SLM, zones, program registry, refuse/fail/wrong-result knobs, host-versus-device byte counters) and `KvLowerMock` (16-byte keys, unordered list that reorders on every write, `SINKE`/`SIKE`, prefix-only Retrieve, Flush as the durability point). About 600 lines, shared by all three prototypes, for conformance and counters only.
3. Conformance suite of 14 properties, written before any prototype. It includes root-after-objects, torn writes, head CAS races, epoch/replay, GC pin protocol, bounded memory, batch equivalence, sweep tolerance, offload equivalence and refusal, and fencing.
4. Bench driver. Counts first (syncs, requests by kind, bytes, GC copy bytes, peak RAM), wall time second with the A/A noise floor measured first. A baseline from the unmodified code is captured first.
5. After integration: traits in `chunk-store` (avoids a new crate edge), local backend from `FileIo`, `mem.rs` as the fault world, `content.rs::storage()` as the only composition point. Machine-local scratch (gc-tmp, extsort, rehash-tmp), flock locks, `mount.lock`, `ctl/` and `gc.*` spool stay Local.

Dead code to delete at integration: `slicefs-traits` `BlockStore`/`DedupIndex` and `cas-local`.

### Critical Pitfalls (see PITFALLS.md)

1. **Comparison bias** (unequal effort, criteria after data, one metric, warm cache, Docker/OrbStack noise). Pre-register criteria, weights, gates, workloads, run counts, noise and tie-break rules before any prototype code. Separate hard gates from scores. Use equal time boxes, one harness, and an independent reviewer. Decide on counts first. Inject fixed latency for S3 and call the numbers "shape, not S3 truth".
2. **Hidden whole-file reads and POSIX leaks.** No trait default that allocates in proportion to file size. Add a memory test (1 GiB streamed write, 256 MiB read) on every backend. State the "removed file stays readable through an open handle" rule in the contract and test it, because S3 DELETE gives 404 mid-read.
3. **Root published before data is durable.** Name the durable point per operation. The mock must model acknowledged-but-not-durable per backend flavour, and a PUT in flight at crash is wholly absent or wholly present. Keep the local order exactly as is during migration.
4. **GC on object stores.** No punch, so compaction by rewrite, with write amplification as a pre-registered number. The touched set is in-process only. Use retire-then-purge with a grace bound, and test it by parking a writer between dedup hit and root publish. Multi-process S3 GC is explicitly out of scope.
5. **Network I/O under ranked locks, and a big-bang migration.** No backend call under `Rank::Store` or above, and add a hold-time budget. Migrate in strangler order: adapter first, then Pack/Idx/Run/Manifest/Trust one kind at a time, port `MemIo` with every switch kept, then log and control files one component per PR, then delete the old seam. Add a log-side fault mock before moving the log.

Also watch these items. `exists`/`list` must return `Result`. Conditional-write support differs by server, so probe at open. Multipart abort and a startup sweep are needed. Never use ETag as a content hash. The `MemIo` switch inventory must be preserved, each with a test that fails when the fault is removed.

## Open Owner Decisions

These are collected from ARCHITECTURE.md (D1 to D7) and from conflicts or gaps across the four files (D8 to D12). They override nothing the owner already decided. They set the crash-semantics and NVMe scores, so settle them before the scoring rule is pre-registered and before any prototype runs, except where marked reversible.

| # | Decision | Research recommendation |
|---|----------|-------------------------|
| D1 | What `fsync` promises on S3: host-durable (local log) or store-durable (commit per fsync) | Host-durable by default, documented. After losing the host disk, the store rolls back to the last commit (30 s by default). Store-durable as an option (fsync = seal PUT + CAS, tens of ms, one small pack per fsync). The largest single term in the crash score of every design. |
| D2 | Is the write log part of the store, or a per-host journal | Per-host journal. `LogStore` is always local in v2.5. Prototypes must still show the log role implemented on local FS and the mock, and score "could it be remote later" as a note, not a gate. |
| D3 | Head record shape: registry checkpoint inside `head` (up to 32 MiB per ref change today) or a content key pointing to a checkpoint object | Content key if the scoring shows a ref change costing more than one request. Otherwise keep today's shape. Measure the CAS cost on S3 first. |
| D4 | Does the S3 backend ship in the product, or stay lab code | Lab code for v2.5, archived as a tag if it loses. The product gets the local backend only. The abstraction must still carry S3 and the bench must run it. |
| D5 | Local layout: byte-identical (A, C) or accept a head move (B) | Accept, with an `incompat` flag on FORMAT (no store backward compatibility is required). Only if the ADR picks a design that needs it. Do not change the format earlier for tidiness, because that would make migration failures impossible to bisect. |
| D6 | Trust model for device-side work: may the host rely on a device saying "verified" or "chunked" | No. Integrity is checked by a sampled host re-verify, and a bit-exact host replay of a sample of ingest results. The device is never the only verifier of scrub. A wrong device result must be caught before any delete (criterion N4). |
| D7 | Weight of the NVMe criterion, and whether v2.5 integrates the engine layer (C over B) or only what the local backend needs | Weight 20% of the total, with knock-outs on N2 and N4. Integrate the top trait over today's `PackIo` first. Integrate the lower traits only if the ADR picks C over B. Integrating both layers is the largest cost, and the R1 to R10 rules apply either way. |
| D8 | Scope of "temp and control files" in the prototypes | Show the split, do not force everything through the object interface. gc-tmp, extsort, rehash-tmp, `ctl/`, `gc.*` spool, flock locks and the punch probe are Local by contract. `mount.lock` becomes the writer fence (and the exists-then-write race is fixed). FORMAT moves behind the trait because it is store identity. Score the split itself. |
| D9 | Sync or async trait | Sync, with a private multi-thread runtime inside the S3 backend only. Local FS must not take a thread hop. Reversible, so the prototype can confirm it. A rusty-s3 + ureq sync client stays a fallback if the owner wants no async code in the daemon. |
| D10 | S3 test server and CI lane | VersityGW 1.11.0 (main) and RustFS 1.0.7 (second). Gate the choice with a threaded in-process `object_store` create-race test as the first S3 task. Fault-mock lane on every PR. Server lane on `main` and by hand. Reversible, so the owner can delegate this one. |
| D11 | Pre-registered numbers: "no bench loss" tolerance, hard-fail thresholds, per-criterion weights, run counts, noise rule, tie-break | Owner sets the weights. Research suggests the example of local benches within 2% median and 5% p99 of the baseline, cold and warm runs, an A/A noise floor, and counts before wall time. Gates (conformance on all three backends, memory bound, ordering contract, GC safe, coverage) are pass/fail. Scores decide among survivors. The document is frozen at the first measurement, and any change is a dated amendment. |
| D12 | Where traits and the lab live | Lab in a separate excluded workspace (`labs/storage-lab/`), so prototype code never counts toward the 95% floor and S3 deps stay out of the product `Cargo.lock`. Product traits go in `chunk-store`, since `metadata` already depends on it. Decide a new crate in the ADR only if two crates need the traits without `chunk-store`. Losers are archived as tags and winning traits are rewritten, never promoted from lab code. |

One open item is not an owner decision but needs a note in the ADR. PROJECT.md earlier named four backends and an NVMe simulator. Keep it aligned with the 2026-12-02 scope (local FS, S3, mock; NVMe code postponed).

## Implications for Roadmap

Seven suggested phases. Dependencies force the order: the baseline and scoring rule precede any measurement, and the harness and suite precede the prototypes. The three prototypes then run in parallel, and the ADR waits for all of them. Integration is split into steps that keep tests green.

### Phase 1: Baseline, scoring rule and owner decisions
**Rationale:** "No bench loss" cannot be checked without a baseline of the unmodified code, and a rule written after data is worthless (the v2.3 Phase 25 precedent).
**Delivers:** Baseline of `chunk-bench`, `index-bench`, the Boost mount run, `crash_load`, test wall times and coverage. A `MemIo` switch inventory (uses per switch). A `std::fs` call-site inventory. The frozen pre-registration document with D1 to D12 settled.
**Addresses:** Bench numbers criterion, code-impact baseline.
**Avoids:** Comparison bias, bench noise (environment record: idle host, same sync mode, cold and warm), criteria edited after data.

### Phase 2: Lab, facade, fault world and conformance suite
**Rationale:** The suite must exist before the prototypes, or it encodes the first prototype's accidents. The shared mocks are written once.
**Delivers:** `lab-core`, `lab-world` (`FaultWorld` with ack-is-durable and dirty-window models, `DeviceMock`, `KvLowerMock`), `lab-conformance` (14 properties), `lab-s3` with the threaded create-race gate on VersityGW and RustFS, `lab-bench` with counters, and `FilesOverBlobs` (the shared S3 path).
**Uses:** `object_store`, a private tokio runtime, VersityGW, RustFS, Docker network in OrbStack.
**Implements:** Facade and the `Metered`/`Retrying`/`FaultInjecting` decorators.
**Avoids:** Whole-file-read defaults (memory test), removed-file semantics (contract test), root-before-data (crash model flavours), wrong S3 test target (fault mock plus one real server), `MemIo` switch loss.

### Phase 3: Three prototypes in parallel
**Rationale:** Equal time boxes, the same suite, the same harness and the same backends. Each prototype runs on local FS, S3 and the mock. Each covers chunk/pack data, root and write log, and temp/control files (with the Local split of D8), and each follows R1 to R10. Use three worktrees, one per prototype.
**Delivers:** A (file-ish `FileStore`), B (`BlobStoreBatch` + `RefStore` + `LogStore`, epoch rule), C (batch `ObjectEngine`, `HostEngine` over B or `PackIo`). Each has its facade impl, per-trait tests, and recorded lines of code and days.
**Avoids:** Network I/O under ranked locks (hold-time budget), GC deleting on publish (retire-then-purge with grace), conditional-write drift (probe at open), unequal effort.

### Phase 4: Bench, score and ADR
**Rationale:** Apply the frozen rule, with no edits.
**Delivers:** W1 to W5 results for 3 designs x 3 backends (plus mock lower layers for conformance and counters only). N1 to N5 NVMe scores computed from call counts and the mocks. The ADR (decision, rejected options, D-decisions, which crash checks are not done per backend, S3 write-amplification number). Losers archived as tags. A named reviewer other than the prototype author reads each prototype against the criteria.
**Avoids:** Bench noise deciding the winner, sunk-cost defence.

### Phase 5: Integration step 1, chunk-store onto the chosen traits
**Rationale:** Strangler order, because a big-bang change breaks 2,300 tests and the 95% floor.
**Delivers:** Add traits to `chunk-store`. Implement them for `FileIo` as an adapter with no behavior change. Move Pack, Idx, Run, Manifest and Trust one kind at a time. Port `MemIo` with every switch kept (mutation check). `content.rs::storage()` builds the backend. Each step is its own PR.
**Avoids:** Big-bang migration, lost mock switches, lock-rank bypass, reordered local durability.

### Phase 6: Integration step 2, log, head, FORMAT and control files
**Rationale:** This step has the most risk (the format change under B or C and the new epoch rule). It needs a log-side fault mock first, since the log has none today.
**Delivers:** Segments, write log, head switch, FORMAT and mount lock behind the traits, one component per PR. Crash tests rewritten, Docker kill tests green. The `incompat` flag if D5 requires it.
**Avoids:** Root-before-data and the epoch crash window, and the racy `mount.lock`.

### Phase 7: Cleanup, docs and close-out
**Delivers:** Delete `BlockStore`/`DedupIndex` and `cas-local`. Adapt the benchmarks. Put `statfs` and size walks behind `capacity()`/`usage()`. Add `docs/design/storage-backends.md`. Update `store-format.md`, `write-log.md` and `chunk-store.md` (checkpoint table). Rename `PackIo` last. Gate: all tests green, no bench loss against the baseline, coverage at or above 95.00% (checked per PR, not only at the end), safety gates run once on the migration branch, `std::fs` grep shows only the local backend, Local scratch and tests.

### Phase Ordering Rationale

- Baseline and pre-registration first, because nothing measured earlier can be trusted.
- The facade, world and suite before the prototypes, so all three are judged on the same properties.
- The prototypes in parallel only after Phase 2. The ADR only after all three.
- Phase 5 before Phase 6: chunk-store has a mock and 2,300 tests, while the log side has neither, so build the log mock first.
- The NVMe criterion is computed from call counts and mocks, which is why the two small mocks live in Phase 2 and no simulator phase exists.

### Research Flags

Phases likely needing deeper research during planning (`/gsd-plan-phase --research-phase <N>`):
- **Phase 2:** Conditional-write behavior of the chosen S3 servers under a threaded race. The multipart-lost-race case cannot be produced by a local server, so it needs the fault mock. The `MultipartStore` abort path in `object_store`. The `aws-lc-rs` build in the Docker image. The faithful device-mock requirements (program table, range sets, in-use refusals, volatile SLM).
- **Phase 3:** B's epoch rule, which is a new correctness argument that needs the most crash testing. C's GC protocol (`gc_begin`/`gc_feed`/`gc_finish` and the touched-set rule) and its `Maintenance` surface (about 25 `ChunkStore` methods used by `scrub`, `stats` and `rehash`). Streaming upload sizing (pack size vs the 10,000-part cap).
- **Phase 6:** The log and head crash window, registry-size CAS cost (D3), and how much of the segment code needs the fault mock.

Phases with standard patterns (skip research-phase):
- **Phase 1:** Baseline capture and pre-registration follow v2.3 Phase 25 practice.
- **Phase 5:** Strangler migration with an adapter. The seam and mock already exist.
- **Phase 7:** Deletion, renames and docs.
- **Phase 4:** Mechanical application of the frozen rule. The only judgment is the owner's.

## Confidence Assessment

| Area | Confidence | Notes |
|------|------------|-------|
| Stack | HIGH | Crate versions from the crates.io API, `object_store` read from the published crate, three S3 servers probed in Docker (the small-body races are weak, only the 40 MB race is strong). NVMe tool facts are HIGH for FEMU and SPDK docs and MEDIUM for spec details. |
| Features | MEDIUM | AWS, R2, GCS and the restic, kopia, libgit2 and Perkeep interfaces were fetched. MinIO, Delta and SNIA claims are second-hand. NVMe KV bit positions and CP program types were lost in text extraction. |
| Architecture | MEDIUM | The code map is read directly (HIGH). The three designs are proposals. The trait sketches only passed `cargo check` for shape and object safety, and nothing is built or measured. |
| Pitfalls | MEDIUM-HIGH | Code-derived pitfalls are HIGH. S3 limits and server differences are MEDIUM. Request-rate limits and the GCS/MinIO conditional behavior are LOW or unverified. |

**Overall confidence:** MEDIUM

### Gaps to Address

- **NVMe spec facts.** The NVMe PDFs could not be read as text. STACK.md cites the FEMU implementation of CP/SLM 1.2, while ARCHITECTURE.md cites ratified revisions KV 1.4, CP 1.3 and SLM 1.3, read through a lossy decode. Get the ratified PDFs before the ADR and re-check: Store durability vs Flush, a Retrieve offset, Execute Program parameter limits, and whether a program may touch an LBA namespace directly. No standard program exists (the PUID registry is a placeholder), and whether eBPF can host a store is not established. The contract needs only an operation with a host fallback, and this does not block the mocks.
- **MinIO conflict.** ARCHITECTURE.md and PITFALLS.md plan on MinIO, while STACK.md found the upstream repo archived and recommends VersityGW and RustFS. Follow STACK.md and treat the MinIO references as superseded. Settle by the Phase 2 race gate.
- **Lab placement vs a feature-gated crate.** ARCHITECTURE.md puts the S3 code in the excluded lab and STACK.md describes a feature-gated crate. Both agree that nothing S3-related enters the default daemon build in v2.5. Choose per D12.
- **Format-change timing.** PITFALLS.md advises against a format change in the migration milestone, while ARCHITECTURE.md accepts B's head move. Resolved by D5: change the format only if the ADR picks a design that needs it, and then in its own PR.
- **Hashing share `p` of write time** is not measured, and it decides whether `ingest` (level P) is worth a level. At today's scale the pushdown value is low for exists and index lookup, and high for compaction, scrub and sweep at the 1B-object goal.
- **Cold-open cost** of a remote store (index rebuild) and an S3 read cache design are not measured or designed. The bench reports uncached numbers and counts requests.
- **Unmeasured S3 numbers:** latency and PUT/LIST price. Do not quote them in the ADR before measuring. Inject fixed latency (for example 20 ms and 80 ms) and report per-request counts.
- **Direct `std::fs` sites** outside `PackIo` were not audited line by line (`slicefs-cli` especially). Phase 1 produces the inventory.
- **Real AWS S3, R2, GCS** are not in CI. A manual run is recorded once for the ADR.

## Sources

### Primary (HIGH confidence)
- Repository code and docs read by the researchers: `crates/chunk-store/src/{pack_io,mem,retry,lib,index,run,locality,extsort,sync}.rs`, `crates/metadata/src/{wal,segment,mount_lock,store_io}`, `crates/slicefs-cli/src/{content,header,roots,ctl,online_gc,gc_pacing,mount}.rs`, `docs/design/{chunk-store,store-format,write-log}.md`, `docs/research/{nvme2,arena-spikes}.md`
- crates.io API (2026-12-02) for `object_store`, `tokio`, `aws-sdk-s3`, `opendal`, `s3s-fs`, `rusty-s3`, `rbpf` and others. The `object_store`, `s3s-fs` and `opendal` crates unpacked and read.
- Probe runs against VersityGW 1.11.0, RustFS 1.0.7 and s3s-fs 0.17.0 in OrbStack Docker, and the SPDK `kvmalloc` lane-B probe
- AWS S3 User Guide pages on conditional writes, consistency, multipart limits, ListObjectsV2, and directory-bucket append
- FEMU `master` docs (KV, CSD, CP/SLM modes), SPDK v26.09 changelog and headers, Cloudflare R2 S3 API docs, GCS request preconditions
- restic, kopia, rustic, libgit2, go-datastore, Perkeep and desync interface sources

### Secondary (MEDIUM confidence)
- AWS What's New posts (2024-08, 2024-11), the OVHcloud and R2 conditional-write docs, the `object_store` docs, JuiceFS, ZeroFS, SlateDB and borgstore overview pages
- NVMe KV 1.0e text (partial extraction), SNIA KV Q&A, the SNIA slides on computational storage, the UNH-IOL Computational Programs conformance plan, libnvme headers
- VersityGW and SeaweedFS issue titles, RustFS compatibility matrix

### Tertiary (LOW confidence)
- MinIO conditional-write blog and AIStor compatibility page (partly out of date; the community edition was not verified)
- Ratified NVMe KV 1.4, CP 1.3 and SLM 1.3 PDFs read through a lossy text-stream decode. Re-read before the ADR.
- S3 per-prefix request rates, batch-delete page sizes, GCS interop conditional behavior

---
*Research completed: 2026-12-02*
*Ready for roadmap: yes*
