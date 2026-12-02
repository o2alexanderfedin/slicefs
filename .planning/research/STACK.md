# Technology Stack

**Domain:** storage-backend abstraction for an existing Rust FUSE dedup file system (SliceFS v2.5 "Storage backends"; stack additions only)
**Researched:** 2026-12-02
**Scope after the owner changes of 2026-12-02:** backends built in v2.5 are (1) local FS, (2) S3 / object store, (3) in-memory fault mock. The NVMe backend is postponed as an implementation, but its semantics (Computational Programs, Subsystem Local Memory, then Key Value) must shape the traits now: see the NVMe section near the end. S3 stays the main stack focus.
**Confidence:** HIGH for crate versions (crates.io API, 2026-12-02) and for the three server probes (run in Docker, results below). HIGH for the FEMU, SPDK and OrbStack facts (docs and source read, plus two probes run here); MEDIUM for NVMe spec facts (the ratified CP, SLM and KV PDFs could not be read as text); LOW items are marked.

Confidence labels: HIGH = checked first-hand (crates.io API, a published `.crate` unpacked, or a probe that I ran). MEDIUM = read in primary docs or source on `main`, not run. LOW = web search only. The `classify-confidence` seam gives LOW for a web search alone and MEDIUM when cross-checked, and I used the same rule.

## Verdict

1. **S3 client: `object_store` 0.14.2** (Apache arrow-rs project), feature `aws` only, behind one cargo feature in one new crate. It is the only candidate where I checked conditional PUT (`PutMode::Create`, `PutMode::Update`), multipart, ranged GET and the retry code together in the published source. Its `ObjectStore` trait is also the closest ready-made shape of "what S3 can do" (no append, no in-place write, no rename, no hole punch), so it is good study material for the trait design.
2. **Sync use: own one multi-thread tokio `Runtime` inside the S3 backend and call `rt.block_on(..)` from the fuser worker threads.** No async runtime leaks into the rest of SliceFS. Details and rules below.
3. **Local S3 test server for CI: VersityGW 1.11.0 (posix backend) as the main one; RustFS 1.0.7 as the second one.** Both passed my conditional-write probe, including a concurrent create race (exactly one winner). **s3s-fs 0.17.0 failed the race (8 winners of 8)**: use it only for fast API smoke tests, never for lock or CAS tests.
4. **Do not use MinIO or LocalStack.** Both upstream repos are archived. Details in "What NOT to Use".
5. **No new crate for local FS, the memory mock or NVMe in v2.5.** `PackIo`/`FileIo`/`MemIo` stay the reference for those. The three prototypes share one S3 client, so S3 client choice never decides the abstraction comparison. (Optional, only if a prototype builds the compute mock: `rbpf` 0.4.3 as an eBPF VM inside the mock crate.)
6. **NVMe in one line:** the tool the owner remembers is **FEMU on `master`** (KV mode, plus Computational Programs 1.2 and Subsystem Local Memory 1.2 with eBPF programs); it needs KVM and cannot run in OrbStack. The CI path is an in-process device mock, plus SPDK's in-memory KV namespace over NVMe/TCP (verified to run in OrbStack Docker, KV only). The trait must carry an optional "run a program on device memory" capability and must not copy the stock KV limits.

## Recommended Stack

### Core Technologies

| Technology | Version | Purpose | Why Recommended |
|------------|---------|---------|-----------------|
| `object_store` | 0.14.2 (2026-09-15, MSRV 1.85) | S3 client for the S3 backend of all 3 prototypes | `put_opts` with `PutMode::Create` (sends `If-None-Match: *`, maps 412/304 to `AlreadyExists`) and `PutMode::Update(etag)` (sends `If-Match`, retries on 409, maps 404 to `Precondition`). `get_range`/`get_ranges`/`get_opts` with range and `if_match`. `put_multipart` + `WriteMultipart` (5 MiB default chunk). `copy_opts` with `CopyMode::Create`. `S3ConditionalPut` defaults to `ETagMatch` (HIGH: read in the 0.14.2 `.crate`). Retry and backoff are built in. 168 unique crates with tokio (HIGH: `cargo tree`, host target). |
| `tokio` | 1.54.1 (2026-10-21) | Private runtime inside the S3 backend only | Needed by `object_store`. The workspace already lists `tokio = "1"` with `full` but no member uses it; for v2.5 use features `rt-multi-thread`, `time` only, in the S3 crate, not in `[workspace.dependencies]` with `full`. |
| VersityGW | v1.11.0 (2026-11-06; Hub image amd64+arm64) | Local S3 server for tests and the bench, posix backend | Active (pushed 2026-12-02). Passed the probe (below). The `rusty-s3` project also runs its CI on it (HIGH for the probe, MEDIUM for the CI claim). Starts in 1 s, no setup beyond two env vars. |
| RustFS | 1.0.7 (2026-11-26; Hub image amd64+arm64) | Second S3 server, to cross-check the first | Passed the same probe. Its compatibility matrix lists conditional writes as supported (MEDIUM from the doc, HIGH from the probe). Younger project: use as second opinion, not as the only server. |

### Supporting Libraries

| Library | Version | Purpose | When to Use |
|---------|---------|---------|-------------|
| `futures` | 0.3.34 | `StreamExt` for `list`/`delete_stream` results | Only inside the S3 crate (object_store returns streams). |
| `bytes` | already pulled by `object_store` | Zero-copy payload for `PutPayload`/`get_range` | Only inside the S3 crate; do not leak `Bytes` into the new traits (use `&[u8]` and caller buffers to keep the "no whole file in RAM" rule). |
| `s3s-fs` | 0.17.0 (2026-09-24, MSRV 1.96) | In-process / one-binary fake S3 for quick API smoke tests | Fast lane only (a Rust dev-dependency or `cargo install s3s-fs --features binary`). Not atomic for conditional PUT (see probe). Needs Rust 1.96+; the repo toolchain is 1.100, so fine. |
| `opendal` | 0.59.5 (2026-10-18, MSRV 1.91) | Reference only: read its `Capability` struct | Do not add as a dependency. Copy the idea: a backend reports capability flags (`write_can_append`, `write_with_if_not_exists`, `write_with_if_match`, `write_multi_min_size`, `copy_with_if_not_exists`, `delete_with_if_match`), exactly like `PackIo::can_punch` today. |

### Development Tools

| Tool | Purpose | Notes |
|------|---------|-------|
| Docker (OrbStack on macOS; `docker run` in GitHub Actions `ubuntu-latest`) | Run the S3 server next to the test container | Put server and test container on one user network (`docker network create`); tests reach it by container name. Never mount the FUSE file system on the host. |
| `amazon/aws-cli:latest` (image) | Probe script for new servers | `--entrypoint sh`, then `aws s3api put-object ... --if-none-match '*'` (flags `--if-none-match` and `--if-match` exist in current CLI). |
| Probe scripts (to be committed by the first S3 task) | Conformance check of a server before it is trusted | Sequential checks and a concurrent create race with a 40 MB body (see "Probe results"). |

## Sync use of an async client (the fuser worker pool)

SliceFS has no async runtime. The S3 backend owns one:

```rust
// inside crates/<s3 backend crate>, behind feature "s3"
struct S3Backend { rt: tokio::runtime::Runtime, store: Arc<dyn object_store::ObjectStore> }
impl S3Backend {
    fn new(...) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2).enable_all().thread_name("s3-io").build().unwrap();
        ...
    }
    fn get_range(&self, key: &str, off: u64, len: usize) -> io::Result<Vec<u8>> {
        self.rt.block_on(async { /* store.get_range(..) */ }).map_err(to_io)
    }
}
```

Rules (HIGH, from the tokio `Handle` docs, fetched 2026-12-02):
- `Handle::block_on` **panics inside an async context** (inside `Runtime::block_on`, `Handle::block_on` or `#[tokio::main]`). SliceFS threads (fuser workers, flusher, GC) are plain `std::thread`s, so this is safe as long as no SliceFS code ever runs on a runtime worker. Never call a backend method from inside a `rt.spawn`ed task.
- With `Handle::block_on` on a **current_thread** runtime, IO and timers are **not driven** (the docs: only `Runtime::block_on` drives them). Use a **multi-thread** runtime, so its workers drive IO while the calling thread parks. This is why the code above uses `new_multi_thread`.
- Map `object_store::Error` to `io::Error` kinds: `NotFound` to `NotFound`, `AlreadyExists` to `AlreadyExists`, `Precondition`/`NotModified` to a new explicit "precondition failed" kind in the trait's error type (do not hide a CAS loss as a generic IO error), everything else to `Other`/retry. Timeouts: object_store retries itself; add a hard per-call deadline in the backend so a worker never waits unbounded (the repo already has 10-15 s wait limits for steps).
- Per-call cost is a network round trip (ms), so the trait must be **coarse**: ranged reads of whole chunks/pages, whole-object puts, no 4 KiB `write_at` calls. This is a trait-design input, not a library detail.
- The runtime adds 2 threads and its own memory; it is created only when an S3 store is opened. Local FS stores never build it.

## What S3 can and cannot do (design inputs for the three prototypes)

| Need in SliceFS | S3 reality | Consequence |
|-----------------|-----------|-------------|
| `write_at` / `set_len` on an open pack | None. Objects are immutable. No append on normal S3 buckets. | Pack and segment writers must buffer a bounded window and upload as multipart parts, or the unit of storage becomes a small immutable object. Part min 5 MiB except the last, max 10,000 parts (AWS limits, MEDIUM; object_store default chunk 5 MiB). Never hold a whole pack in RAM: stream parts. |
| `sync` / `F_FULLFSYNC` | PUT or `CompleteMultipartUpload` that returned 200 is durable and strongly consistent (S3 since 2020; MEDIUM, not re-fetched). | "Sync" = complete the upload. An unfinished multipart upload is invisible and costs money: add a lifecycle rule or an abort-on-recovery step. |
| `write_durable` (atomic replace) | Single PUT is atomic. | Maps directly. |
| Create-if-absent (mount lock, `create(num)` "must not exist") | `If-None-Match: *` on PutObject, CompleteMultipartUpload and CopyObject (AWS docs, 2024-08). 412 if it exists; 409 on a racing delete. | `object_store` supports it for PutObject only: **`PutMultipartOptions` has no mode** (HIGH, source), so a multipart upload cannot be create-if-absent through `object_store`. Fine for content-addressed immutable packs (re-upload of the same bytes is harmless); a lock or a head pointer must be a small single PUT. |
| Compare-and-swap of the root-log head | `If-Match: <etag>` on PutObject. Missing key: AWS answers 404, R2 and s3s-fs answer 412; VersityGW and RustFS answered `NoSuchKey` in my probe. | Treat 404 and 412 as the same "lost CAS". `object_store` already converts 404 to `Precondition` for `PutMode::Update` (HIGH, source). |
| `punch` (free blocks) | None. | `can_punch() = false`; GC frees space by deleting whole objects, so packs on S3 should be small enough to delete (this is a design input for pack size, and a real difference between the prototypes). |
| `map_run` (mmap) | None. | Already optional (`Option<RunMap>`); S3 returns `None` and lookups use ranged GET. |
| rename | None (copy + delete, not atomic). | Do not put "rename" in the trait for S3; use `write_durable` of the final name. |
| list | `ListObjectsV2` with prefix and delimiter, 1,000 keys per page. | Fine for `list()`; paginate; no ordering guarantee beyond lexicographic. |

## Probe results (run 2026-12-02 in OrbStack Docker, x86_64 host, `amazon/aws-cli:latest` as client)

Sequence: create twice with `--if-none-match '*'`; `--if-match` with a wrong ETag; `--if-match` with the right ETag; `--if-match` on a missing key; ranged GET `bytes=1-3`; then 12 parallel creates of one key (small body) and 12 parallel `If-Match` writes with one ETag; then 8 parallel creates of one key with a **40 MB body** (the check runs at the start of each request while all bodies are still in flight, so a "check, then write" server lets several through).

| Server (version, image) | create 2nd time | wrong `If-Match` | `If-Match` on missing key | ranged GET | race, small body | CAS race | race, 40 MB body | Verdict |
|---|---|---|---|---|---|---|---|---|
| VersityGW v1.11.0 (`versity/versitygw`, posix) | 412 | 412 | `NoSuchKey` | ok | 1 winner | 1 winner | **1 winner** | Use (main) |
| RustFS 1.0.7 (`rustfs/rustfs`) | 412 | 412 | `NoSuchKey` | ok | 1 winner | 1 winner | **1 winner** | Use (second) |
| s3s-fs 0.17.0 (`cargo install s3s-fs --features binary`) | 412 | 412 | 412 | ok | 1 winner | 1 winner | **8 winners** | Smoke tests only |

- Evidence is HIGH for these rows, with a limit: the CLI starts processes about 100 ms apart, so the small-body races are weak; only the big-body race is strong. A threaded in-process race test with `object_store` (N threads, `PutMode::Create`, one key, repeat 1,000 times) must be the **first S3 task** and gate the server choice. It also proves the client path.
- The s3s-fs result matches its code: `put_object` calls `object_path.exists()` and writes later, with no lock (HIGH, 0.17.0 source). It is a fine mock for "does the code speak S3", not for "is my lock correct".
- VersityGW has open issues on concurrent PutObject/DeleteObject on one key (#2200) and on torn objects in sidecar mode after SIGKILL (#2708) (MEDIUM, issue titles). Use the plain `posix` mode as in the probe; do not use `--sidecar`. Do not use it to prove crash behavior of the server itself; crash semantics of S3 come from the AWS docs and from the mock.
- Not probed: Garage (`dxflrs/garage`, Hub tags are commit hashes, pushed 2026-12-02), SeaweedFS (4.56, 2026-11-30; issue #12208 shows concurrent `If-None-Match` CompleteMultipartUpload had a race, now closed). The Garage compatibility page lists the multipart, list and copy endpoints as implemented but says nothing about conditional headers (LOW). Garage needs a cluster layout step before use. Skip both in v2.5 unless the owner wants a real "distributed" server later.
- Real AWS S3 is not in CI (no account in a public repo). Its behavior is specified by the AWS doc page "How to prevent object overwrites with conditional writes" (HIGH: fetched): first of concurrent writers wins, others get 412; 409 on a racing delete; `CompleteMultipartUpload` fails with 412 if another writer created the key during the upload. The prototype tests must include this "multipart lost the race" case against the fault mock, because no local server above is guaranteed to produce it.

## Installation

```bash
# New crate (name decided in the roadmap), feature "s3" off by default in the daemon build
# crates/<s3-backend>/Cargo.toml
#   [dependencies]
#   object_store = { version = "=0.14.2", default-features = false, features = ["aws"], optional = true }
#   tokio        = { version = "1.54", default-features = false, features = ["rt-multi-thread", "time"], optional = true }
#   futures      = { version = "0.3", default-features = false, features = ["std"], optional = true }
#   [features]
#   s3 = ["dep:object_store", "dep:tokio", "dep:futures"]

# Test servers (Docker, one network)
docker network create s3t
docker run -d --name vgw --network s3t -e ROOT_ACCESS_KEY=testuser -e ROOT_SECRET_KEY=testsecret \
  -v "$PWD/vgw-data:/data" versity/versitygw:v1.11.0 --port :7070 posix /data
docker run -d --name rfs --network s3t -e RUSTFS_ACCESS_KEY=rustfsadmin -e RUSTFS_SECRET_KEY=rustfsadmin \
  -v "$PWD/rfs-data:/data" rustfs/rustfs:1.0.7 /data

# Client config in tests: endpoint http://vgw:7070, region us-east-1, path-style, allow_http, static keys
#   AmazonS3Builder::new().with_endpoint(..).with_region("us-east-1").with_allow_http(true)
#       .with_bucket_name("slicefs").with_access_key_id(..).with_secret_access_key(..)
#       .with_conditional_put(S3ConditionalPut::ETagMatch)
# Create the bucket once (aws s3api create-bucket) before the test run.
```

Notes for CI (GitHub Actions `ubuntu-latest`, public repo): `docker run` the server in a step (or a `services:` container), wait on a port check with a loop (not a fixed sleep), run the Rust tests in the existing Linux test container on the same network. Pin the server image by tag (and digest once chosen); both listed images have amd64 and arm64 builds, so OrbStack on either Mac architecture works. Do not run the S3 lane on every PR if it costs minutes; follow the repo's "short waits, heavy runs by hand/main/ci" rule: a quick lane with the in-process `MemIo`-style fault mock on every PR, the VersityGW lane on `main` and by hand.

## Alternatives Considered

| Recommended | Alternative | When to Use Alternative |
|-------------|-------------|-------------------------|
| `object_store` 0.14.2 | `aws-sdk-s3` 1.163.0 (+ `aws-config` 1.13.4, MSRV 1.94.1) | Real AWS fidelity (SSE-KMS, S3 Express, every checksum) is needed. Costs 266 unique crates vs 168, async only, a much larger compile. Has `if_none_match` and `if_match` on PutObject and CompleteMultipartUpload. Not worth it for a prototype comparison. |
| `object_store` 0.14.2 | `opendal` 0.59.5 (MSRV 1.91; `blocking` feature) | Many backends from one API are wanted. Has a blocking `Operator` and per-service capability flags, 137 crates with `services-s3`. But its blocking operator needs a tokio runtime handle at construction, it is 0.x with frequent breaking releases (0.59 now), and it hides S3 details (for example, multipart conditional behavior) that the comparison must see. Study the `Capability` struct; do not depend on it. |
| `object_store` 0.14.2 | `rusty-s3` 0.12.0 (sans-IO signing, MSRV 1.89) + `ureq` 3.5.2 (sync HTTP) | A truly sync client with no tokio at all, 102 crates. Real option for the final product if the owner wants no async code in the daemon. **Unverified for this work:** I did not check conditional-header signing, multipart orchestration, XML parsing and retries there; you write the multipart state machine and retries yourself. Decide after the prototypes if the S3 backend survives. |
| `object_store` 0.14.2 | `rust-s3` 0.39.0 with feature `sync` (attohttpc) | Same wish for sync; 121 crates with `sync-rustls-tls`. It has `put_object_with_headers` (so an `If-None-Match` header can be set) but I did not verify error mapping or multipart in sync mode. LOW. |
| VersityGW | `s3s-fs` as the only server | Never for CAS or lock tests (not atomic). Good for in-process smoke tests with no Docker. |
| VersityGW + RustFS | SeaweedFS 4.56, Garage | Only when testing against a "real" clustered store. Not probed; see above. |

## What NOT to Use

| Avoid | Why | Use Instead |
|-------|-----|-------------|
| MinIO (`minio/minio`) as the CI server | The GitHub repo is marked archived and its README says it is no longer maintained (last release 2025-10-15; `docker manifest inspect minio/minio:latest` returned "denied: authentication required" on 2026-12-02). A test server that gets no fixes will drift from S3. | VersityGW, RustFS |
| LocalStack | Repo archived (last release v4.14.0, 2026-02-26). | VersityGW, RustFS |
| `rusoto` | Dead for years; replaced by the official SDK. | `object_store` |
| `aws-sdk-s3` in the daemon default build | 266 crates, async, long compile, no gain for the abstraction decision. | `object_store` behind feature `s3` |
| tokio, reqwest, TLS in the default daemon build | S3 is prototype and bench work in v2.5. The local FS backend must not pay compile time, binary size or attack surface for it. | Cargo feature `s3` in its own crate; the daemon enables it only when a later milestone ships S3 |
| A second S3 client for "comparison" | The three prototypes must differ in the abstraction, not in the HTTP client. | One client, one set of server settings, for all three |
| `sled` (0.34.7, last release 2024-10-11) | Unmaintained. | The in-process device mock (own code) |
| `fjall` 3.1.13, `rocksdb` 0.25.0, `redb` 5.0.1 as a "KV emulation backend" | The mock must reproduce device semantics (volatile cache, torn writes, atomic units, faults), which a general KV library hides; the repo also decided against fjall for the chunk index (second-process open, size). | The in-process device mock |
| NVMeVirt, QEMU `nvme` as the NVMe test device | NVMeVirt: module plus boot parameter, Samsung-style KV opcodes, no CP/SLM. QEMU `nvme`: no KV, no CP. | FEMU `master` by hand; SPDK `kvmalloc` in Docker for KV |
| Trait methods that need random-offset writes, truncate, rename or hole punch on every backend | S3 cannot do them; a trait that requires them forces an emulation layer that hides cost. | Optional capabilities, queried (`can_punch`-style), or whole-object semantics |
| Treating a passing s3s-fs run as proof of lock or CAS correctness | It admitted 8 of 8 concurrent creates. | The race gate on VersityGW and RustFS plus the fault mock |

## Stack Patterns by Variant

**If the prototype writes packs and segments as objects (no append):**
- Use `put_multipart` (`WriteMultipart`) with a fixed bounded window (5 MiB part size, at most a few parts in flight), upload on seal, finish with `CompleteMultipartUpload`.
- Because the "no whole file in RAM" rule applies on the S3 path too. Add an abort of unfinished uploads on open (`list_multipart` is not in `object_store` 0.14.2's main trait; use a lifecycle rule or a name-based cleanup; check the `MultipartStore` trait in `object_store::multipart` in the first S3 task).

**If a record must be visible before a pack is sealed (root log, write log):**
- Use small immutable segment objects (one PUT each), and a head pointer object updated with `If-Match` (or a create-if-absent chain `seg-<n>`).
- Because S3 has no append and `If-None-Match` on a numbered key gives a lock-free "append" with one winner.

**If the backend is the fault mock:**
- Extend the existing `MemIo` pattern (counted, failable operations) to the new trait, and add S3-specific faults: 412 on create, 409 on racing delete, 404 on `If-Match`, multipart `Complete` that loses a race, a part upload that fails after N parts, a response lost after the PUT succeeded (duplicate retry).
- Because no local server produces these on demand, and `object_store` retries make "response lost" real.

## Version Compatibility

| Package A | Compatible With | Notes |
|-----------|-----------------|-------|
| `object_store` 0.14.2 (MSRV 1.85) | repo toolchain 1.100.0 (Dockerfile `rust:1.100.0-bookworm`) | OK. The host has 1.100.0 and 1.85 installed. |
| `object_store` feature `aws` | pulls `reqwest` (rustls) and `aws-lc-rs` | `aws-lc-rs` needs a C compiler and cmake-free build on Linux amd64/arm64 in the Docker image (not built here; check in the first S3 task, the `ring` feature is the fallback; `aws-base` + own HTTP client is the way to avoid reqwest entirely). |
| `s3s-fs` 0.17.0 (MSRV 1.96, edition 2024) | toolchain 1.100.0 | OK. Built and run in `rust:1.100.0-bookworm` on 2026-12-02 (about 3 minutes). |
| `opendal` 0.59.5 | MSRV 1.91 on crates.io (the repo `main` says 1.95: read the published crate, not `main`) | Reference only. |
| `tokio` 1.54.1 | `object_store` 0.14.2 | OK (crate resolves). Keep tokio out of the crates `chunk-store` and `metadata`. |
| `aws-sdk-s3` 1.163.0 | MSRV 1.94.1 | Alternative only. |

## NVMe devices: Computational Programs, Subsystem Local Memory and Key Value (design input now, implementation later)

The owner moved the NVMe backend out of v2.5 as an implementation, but its semantics must shape the traits and data types now. Weights set by the owner: (1) the **Computational Programs (CP)** and **Subsystem Local Memory (SLM)** command sets come first, because SliceFS may run its own KV or store logic as a program on the device; (2) the stock **Key Value (KV)** command set is third; its limits (16-byte key, value size) are **not** design constraints. Read this section as "what the trait must be able to express", not as "what to build in v2.5".

### What the CP and SLM command sets are (the model the trait must be able to carry)

NVMe 2.1 added both sets (announced 2024-01-16; CP 1.0 first, 1.2 is the revision the FEMU emulator implements). Facts below are from the FEMU CP/SLM doc (HIGH for what FEMU implements), `libnvme` `types.h` (HIGH for opcodes and CSI values), and SNIA/NVMe material (MEDIUM; I could not read the ratified spec text, the PDFs are not extractable here).

| Piece | What it is | Command surface |
|-------|------------|-----------------|
| **SLM namespace** (CSI 03h) | Volatile, byte-addressable memory inside the NVMe subsystem. Dword-aligned addresses and lengths. Lost at controller reset. | I/O: Memory Read 02h, Memory Write 05h, Memory Fill 04h, Memory Copy 01h (copy between SLM and LBA ranges of an NVM namespace, formats 2h and 4h), Flush 00h |
| **Compute namespace** (CSI 04h) | The place where programs live. Reports MAXACT (programs active at once), MAXMEMRS (range sets), MAXMEMR (ranges per set), MAXPB (largest program). | I/O: Execute Program 01h. Admin: Load Program 85h, Program Activation Management 88h, Memory Range Set Management 89h (these opcodes are in `libnvme`) |
| **Programs** | Addressed by a program index (PIND). **Device-defined**: fixed functions of the vendor (compress, hash, copy). **Downloadable**: bytes loaded by the host with Load Program, typed by a program type; the NVMe material proposes **eBPF** as the vendor-neutral bytecode. A program runs to completion on ranges and returns a 64-bit value. | Load (unload) then Activate (deactivate) then Execute. Unload or deactivate of a program in use fails with "Program In Use" (99h). |
| **Memory range sets** | Named lists of (SLM address, length) ranges that a program may touch. A program sees only its set. | Create, delete via 89h. Delete of a set in use fails (95h). |

The data flow of an offload (this is the part that matters for a dedup file system: scan, hash, compress or index work next to the data, and only results cross the bus):

```
host   Memory Copy (LBAs -> SLM) ---> SLM ranges <--- Execute Program(PIND, range set) ---> 64-bit result
host   Memory Read (SLM -> host)  <--- SLM
host   Memory Copy (SLM -> LBAs)  ---> block namespace      # results written back without crossing the host
```

What this means for the trait design (verdict for the prototypes):
1. Keep **two capability classes** in the trait, as `can_punch` already does for hole punching: plain storage operations (read range, write object, create-if-absent, list) and **optional offload operations** (allocate device memory, copy storage to memory, run program by name and range set, read memory). A backend that has no offload says so; the local FS, the S3 and the fault mock return "unsupported" and callers run the same code on the host.
2. An offload call is **command-shaped**: submit with an ID, completion with a status plus one 64-bit result, possibly out of order, with a limit on bytes per command (MDTS) and on active programs. Do not model it as a blocking function that cannot fail half way.
3. A program is **not allowed to fail with a rich error**: FEMU documents that CP defines no status for a failed run, so the device returns the program's own error as Invalid Field. The trait must let a program return a plain `u64` and must treat "program ran but the result is wrong" as a host-side check (for example, a BLAKE3 recheck of a sample).
4. Offloaded work reads and writes **SLM only**. Anything that needs the file system tree (the prolly nodes, the chunk index) must be copied into SLM first. This bounds what can move to the device and fits the "no whole file in RAM" rule (SLM size is small: FEMU allows 1 to 1024 MiB).
5. Data-movement accounting is part of the bench: count bytes host to device, device to host, and storage to SLM per operation. The value of an offload is fewer bytes over the bus, which a wall-clock number from an emulator cannot show.
6. KV on the device is just one program set. A KV or chunk-index "program" in SLM with our own key layout (32-byte BLAKE3 keys, our own list order) removes the 16-byte key limit and the 2 MiB value limit of the stock KV set (FEMU limits). So the trait must **not** copy the stock KV command signature (store options, 16-byte key); it needs "store this object at this ID" and, separately, "run this program".

### Who simulates what (verified 2026-12-02)

| Tool | KV command set | CP + SLM command sets | Host needs | Runs in OrbStack Docker? | Rust access |
|------|----------------|-----------------------|------------|--------------------------|-------------|
| **FEMU** `MoatLab/FEMU`, branch `master` (HEAD 52b29012f227, 2026-12-02; the last tag `femu-v9.0.1` is from 2024-06-20 and **does not have these modes**: pin by commit) | **Yes**: `femu_mode=5`, standard opcodes 01h/02h/06h/10h/14h, keys 1 to 16 bytes, values up to 2 MiB, store-if-exists / store-if-absent bits, hash or LSM index, packing, MNK limit, timing from a NAND model or a fitted Samsung KVSSD model, `Format`, namespaces mixed with block ones | **Yes, both**: `femu_mode=4` with `csd_slm_size` (SLM 1.2, CSI 03h) and `csd_cp=on` (CP 1.2, CSI 04h). Program types: device-defined (copy, FNV-1a), downloadable shared library (type C3h) and **eBPF** via uBPF (type C1h, built with `--enable-csd-ubpf`). Also the older CEMU vendor commands (opcodes B0h to F8h, admin C5h to CDh) with a device memory (FDM), `nr_cu` compute units, `csd_pause` for guest-visible run time. Limits: one memory and one compute namespace per controller; failed program has no status | x86_64 Linux host, **KVM** (`/dev/kvm`), QEMU 10.1 based, guest kernel 6.0+ for KV (generic `/dev/ngXnY`), any kernel for CSD; the FEMU docs say "run it on a physical machine; nested virtualization works but distorts latency" | **No for the VM modes**: OrbStack's VM has no `/dev/kvm` and no `vmx` flag (probe below). **Partly yes for its own tests**: FEMU's CI image builds and runs its qtests in Docker with **no KVM** (qtest accelerator: the test drives the device model directly, no guest OS) | None. A guest talks to it by NVMe passthrough (`nvme io-passthru`, ioctl `NVME_IOCTL_IO64_CMD`). |
| **CEMU** `PDS-Lab/CEMU` (ASPLOS'26, last push 2025-12-31) | No | Vendor commands (not the ratified CP/SLM opcodes); FDM memory; programs as shared library or eBPF (ubpf-cemu); needs a patched Linux 6.8 (`linux-cemu`) | Same as FEMU (it is its base: QEMU 8.0) | No (KVM, custom kernel) | None |
| **OpenCSD / ZCSD** `Dantali0n/OpenCSD` (QEMU 7.2 + SPDK 22.09, last push 2023-11-01) | No | Research CSD on ZNS with eBPF (uBPF), own interface, not CP/SLM; also has an in-memory ZNS backend | QEMU, SPDK, Linux | Not maintained since 2023; no | None |
| **NVMeVirt** `snu-csl/nvmevirt` (last commit 2026-11-19, no tags or releases) | Yes, but with **Samsung-style opcodes** (store 81h, retrieve 90h, delete A1h, iterate B1h/B2h, exist B3h, batch 85h), **not** the ratified 01h/02h/06h/10h/14h (MEDIUM: source on `main`) | **No** (no CP, no SLM; conventional, NVM, ZNS, KV only) | Linux **kernel module**, kernel 5.15+ headers, a physical-memory range reserved with the `memmap=` boot parameter (reboot), 2+ dedicated cores, x86 (it checks `E820` types), no IOMMU interrupt remapping | **No**: needs module loading, boot parameter, PCI | None |
| **QEMU `nvme` device** (master docs) | **No** (no KV in the docs; spec 1.4, zoned, FDP, simple copy, metadata only) | **No** | QEMU | n/a | n/a |
| **SPDK** v26.09 (2026-09-25) | **Yes**, user space: host API `include/spdk/nvme_kv.h` (`spdk_nvme_kv_store/retrieve/delete/exist/list`, KV spec **1.3**), NVMe-oF target passthru of KV namespaces, and a new bdev **`kvmalloc`** = in-memory NVMe KV namespace (RPC `bdev_kvmalloc_create`) | **No** (no CP, SLM or compute symbols in `nvme_spec.h`) | Linux, hugepages normally; `--no-huge -s <MiB>` works | **Yes** (probe below), for KV only | `spdk-sys`-style FFI to a C build; no maintained crate found |
| **xNVMe** `OpenMPDK/xNVMe` v0.8.1 (2026-11-24) | Yes in the host library (`libxnvme_kvs`, KV 1.0c opcodes) | **No** (headers have KV and NVM, none for CP/SLM) | A library, not a simulator; backends: io_uring/ioctl passthrough on `/dev/ng*`, SPDK, libaio | Library yes; needs a device or SPDK target | `xnvme-sys` 0.7.5 (2024-09-17, stale); the safe `xnvme` crate is a 0.0.0 placeholder |
| **Samsung KVSSD** `OpenMPDK/KVSSD` | KV emulator behind the old SNIA KV API (Samsung semantics, not NVMe KV 1.x opcodes); last release v1.4.0 (2019) | No | C/C++ build | Probably yes (user space, in memory), not tried; stale | None |
| **uNVMe** `OpenMPDK/uNVMe` | Samsung user-space driver, last release 2019 | No | | Stale | None |
| **Linux kernel** | No KV driver; since 6.0 a namespace of an unknown command set gets only the generic node `/dev/ngXnY` (commit eb867ee995bd) | No CP or SLM driver; passthrough only | Host must enable `CC.CSS = 110b` | n/a | Raw ioctl (see below) |

The owner's memory ("a framework that simulates NVMe 2.0 features, KV and computational storage") matches **FEMU on `master`**: it is the only maintained tool that has the ratified KV set, the ratified CP 1.2 and SLM 1.2 sets and eBPF downloadable programs in one device model. CEMU is its ancestor for the compute part. (HIGH: read the FEMU docs and the mode table on `master`.)

### Why none of the VM simulators runs in OrbStack (checked 2026-12-02)

A privileged container on this machine's OrbStack (Docker server `linux/amd64`, kernel `7.2.12-orbstack`) shows:
- **no `/dev/kvm`**, and **no `vmx` flag** in `/proc/cpuinfo` (flag `hypervisor` present): there is no nested hardware virtualization, so FEMU and QEMU can only use TCG (software emulation: slow, timing meaningless, and FEMU's run scripts use `-enable-kvm`);
- `/proc/config.gz` has `CONFIG_MODULES=y` but **no NVMe, KVM, UIO, VFIO or HugeTLB option lines**, no `/lib/modules`, no `/dev/nvme*`, no PCI devices, and no `/proc/sys/vm/nr_hugepages`. So NVMeVirt (a PCI NVMe device in a module) cannot load, the kernel NVMe/TCP initiator used by SPDK's own KV test (`nvme connect`) does not exist, and SPDK needs `--no-huge`;
- the kernel headers are exposed at `/sys/kernel/kheaders.tar.xz` and the OrbStack docs say custom modules are "possible but not supported" and need a rebuild at nearly every OrbStack update; one VM and one kernel serve all containers.
These are properties of the OrbStack VM, not of this host's CPU (the host is x86_64; the earlier claim about Apple-Silicon nested KVM does not apply, and OrbStack still shows no `/dev/kvm`).

GitHub-hosted runners: `/dev/kvm` is usable on `ubuntu-latest` after the udev step from the GitHub changelog (2024-04-02, written for 2-vCPU runners; this repo is public, so the 4-vCPU runner applies). MEDIUM; I did not run it. NVMeVirt cannot work there (no reboot, no `memmap=`). A FEMU VM could, with a slow image build (QEMU 10.1 from source) and a guest image; FEMU itself says to prefer physical machines for timing.

### What can run where (recommended lanes)

| Lane | What | Where | Covers | Status |
|------|------|-------|--------|--------|
| **A. In-process mock** (always on) | A Rust device model of KV + SLM + CP semantics (requirements below) | PR CI, OrbStack, anywhere | Trait design, crash and fault tests, offload accounting | To build in the prototypes (extends `MemIo`) |
| **B. SPDK `kvmalloc` over NVMe/TCP, user space** | `spdk_tgt --no-huge -s 1024`, `bdev_kvmalloc_create`, TCP listener on loopback, a user-space host (SPDK or xNVMe) | OrbStack Docker, GitHub `ubuntu-latest` (Docker) | The **real KV wire protocol** and a real KV 1.3 device model without a kernel module | **Verified on this machine** (below). KV only, no CP/SLM |
| **C. FEMU qtests in its CI image** | `hw/femu/container/Containerfile`, `qos-test -p .../femu/femu-tests`, qtest accelerator, no KVM | Docker | Reference for exact command semantics and status codes of KV, CP and SLM (use the tests and docs as the spec to cross-check lane A) | Not run here. The qtest protocol is for C test code, not a convenient Rust host |
| **D. FEMU VM** | `femu_mode=4`/`5` with KVM, guest with passthrough tools | A Linux x86 machine with `/dev/kvm`, by hand | Realistic timing, real program load (shared lib, eBPF) and a Linux guest | Manual lane, later milestone |
| E. NVMeVirt | module on a Linux x86 box | Bare metal or VM with boot parameter | Samsung-style KV, ZNS | Not recommended (no CP/SLM, non-standard KV opcodes) |

**Lane B probe (HIGH, run 2026-12-02 in OrbStack Docker, Debian bookworm, SPDK `v26.09` built from the tag with `scripts/pkgdep.sh`, `./configure --disable-tests --disable-unit-tests --disable-examples --without-fio --without-vhost --without-crypto --without-rdma --without-idxd --without-uring`):** `spdk_tgt --no-huge -s 1024 -m 0x3` started; `bdev_kvmalloc_create -b KVMalloc0` returned the bdev; `nvmf_create_transport -t TCP`, `nvmf_create_subsystem`, `nvmf_subsystem_add_ns`, `nvmf_subsystem_add_listener -t tcp -a 127.0.0.1 -s 4420` worked; the user-space host `spdk_nvme_identify --no-huge -s 256 -r "trtype:TCP ... subnqn:..."` connected over TCP and reported `Namespace ID:1`, `Command Set Identifier: KV (01h)`. I did **not** run a KV store/retrieve (the repo has no ready KV client app; its own test `test/nvmf/target/kv.sh` uses the kernel `nvme connect`, which OrbStack lacks). The build needed `python3-yaml`, `python3-jinja2`, `python3-jsonschema` in addition to `pkgdep.sh` on bookworm, and took several minutes; bake it into a CI image once.

### Rust access to a real or simulated device (later milestone)

- **Generic path, no new crate:** the stable kernel ABI. Open `/dev/ngXnY` (or `/dev/nvmeX` when the controller has one namespace), fill `struct nvme_passthru_cmd64` and call `ioctl(NVME_IOCTL_IO64_CMD)` / `NVME_IOCTL_ADMIN64_CMD` with the workspace's existing `libc` 0.2. About 100 lines; FEMU's own docs use exactly this path (`nvme io-passthru`). It needs a kernel NVMe driver, so it works for lane D and for real hardware, not in OrbStack.
- `nvme-cli-sys` 1.0.0 (2026-07-13, UAPI structs and ioctl numbers) and `libnvme` 0.9.0 (2026-06-01, safe wrapper over the C library `libnvme`) exist and are young. The C library has the CP/SLM admin opcodes and CSI values. Try `nvme-cli-sys` first if a typed struct layer is wanted; do not add either in v2.5.
- User-space over fabrics (lane B): a C FFI to SPDK (`spdk_nvme_connect` with a TCP transport ID, `spdk_nvme_kv_*`) or the C `xNVMe` library. No maintained Rust binding exists (`xnvme-sys` 0.7.5 is from 2024-09-17). Writing a minimal NVMe/TCP initiator in Rust is possible but large; not recommended.
- eBPF for the mock and for downloadable programs: `rbpf` 0.4.3 (2026-11-20) or `solana-sbpf` 0.29.0 (2026-11-30), both a Rust eBPF VM with a JIT. (HIGH for versions; not evaluated for API or limits.)

### What a faithful user-space mock of the device needs (requirements for the prototypes' mock backend)

The mock is lane A, an extension of `MemIo`. "Faithful" means it fails in the ways a device fails, not only that it stores bytes. Required behaviors, each tied to a FEMU or spec fact above:

1. **Command interface.** Submit a command, get a completion (status code type + code, 32-bit result dword, `Do Not Retry` bit). Several commands in flight, completions in any order. Per-command size limit (MDTS; FEMU default 4 MiB). Namespace ID checks (broadcast ID refused). Controller reset drops in-flight commands.
2. **Namespaces by command set.** NVM (blocks, with a volatile write cache, Flush, and an atomic-write unit: a power cut may keep any prefix of unflushed blocks or tear a write at the atomic unit), KV (below), SLM, CP. One memory and one compute namespace per controller is enough (FEMU's own limit).
3. **SLM.** Byte memory of a configured size, dword-aligned access, **volatile**: wiped on reset and on a simulated power cut. Each command atomic as a whole (FEMU: a lock serializes SLM access; a failed transfer changes nothing). Memory Copy between SLM and blocks, with the bytes charged to a counter.
4. **CP.** A program table with PIND, device-defined programs (registered Rust functions, for example copy, BLAKE3 over a range, "find chunk IDs in a page"), downloadable programs (bytes loaded by Load Program, run by an eBPF VM such as `rbpf` with bounded memory and an instruction cap; a shared-library or closure type only as a test shortcut), Activate/Deactivate with a MAXACT limit, memory range sets with MAXMEMRS/MAXMEMR limits, Execute with a 64-bit return value. The "in use" refusals (99h program, 95h range set), invalid-PIND, invalid-range statuses. A program sees **copies** of its ranges and the device writes the changed bytes back when it returns (FEMU semantics); a run cannot touch memory outside its set. A program that never returns holds its compute unit (a fault knob). **Dropped-result fault:** reset or queue deletion during Execute drops the completion but the program still runs and may already have written SLM.
5. **KV namespace** (as a device **service**, not a trait constraint): Store with only-if-exists / only-if-absent bits (status 87h key missing, 89h key exists), Retrieve with a short buffer returning the full size in dword 0, Exist, Delete (missing key succeeds unless the EDNEK feature bit is set), List with pages of keys (order unspecified, stable while no write happens), capacity (MNK and value space) exhaustion status, key and value size limits as **configurable** knobs (default stock 16 bytes and 2 MiB, raise them for our own layout). Writes durable only after a Flush when the volatile write cache is on.
6. **Timing and cost model (optional, switchable).** Per-command latency from simple parameters (read, program, erase page times as in FEMU) so the bench can show queueing; program run time as a parameter (FEMU scales host time by `csf_runtime_scale`, default 3). Bytes moved over the host link are always counted.
7. **Fault injection.** Status faults per opcode and per Nth command; torn write at power cut; lost completion; duplicate completion after retry; capacity exceeded; SLM wipe; program error returned as Invalid Field; controller reset at a chosen command boundary. The same knobs apply to the S3 side of the mock (see "if the backend is the fault mock").
8. **Observability.** Counters by command and by program (calls, bytes in, bytes out, bytes SLM to blocks), and a command log that a test can replay or compare with a FEMU qtest transcript (lane C) to check the mock against the reference device model.
9. **No kernel, no PCI.** It is a library type behind the same trait the S3 and local FS backends implement, so it runs in plain `cargo test` in OrbStack, GitHub runners and on the Mac host (without mounting anything).

Not required: PCI config space, MSI-X, queue doorbells, PRP/SGL parsing, namespace management, protection information, ZNS, multi-controller subsystems or reachability groups (FEMU itself takes shortcuts there, and none of it changes what the file system sees).

### Decision summary for the NVMe part

- **v2.5:** no NVMe crate, no NVMe backend. Put the offload capability class and the command-shaped call into the trait design (points 1 to 6 above) and make the fault mock able to grow KV, SLM and CP (items 1 to 9). A prototype whose trait cannot express "run program P on ranges R in SLM, get a u64" fails the NVMe fit criterion.
- **First NVMe milestone later:** lane A (mock) plus lane B (SPDK `kvmalloc`, KV only) in Docker CI; lane D (FEMU VM with CP, SLM, eBPF) by hand on an x86 Linux machine with KVM; pin FEMU by commit.
- **Not recommended:** NVMeVirt (no CP/SLM, non-standard KV opcodes, module and boot parameter), QEMU `nvme` (no KV or CP), OpenCSD and uNVMe and KVSSD (stale, different interfaces).
- **Open (LOW):** I could not read the ratified CP and SLM specs, so the exact fields of Load Program, the program-type values for downloadable eBPF and the status code list come from FEMU's implementation notes and from slides. Get the CP 1.2 and SLM 1.2 PDFs from nvmexpress.org before fixing any wire-level data type.

## Sources

- crates.io API (2026-12-02): `object_store` 0.14.2, `aws-sdk-s3` 1.163.0, `aws-config` 1.13.4, `opendal` 0.59.5, `s3s` / `s3s-fs` 0.17.0, `rust-s3` 0.39.0, `rusty-s3` 0.12.0, `ureq` 3.5.2, `tokio` 1.54.1, `futures` 0.3.34, `fjall` 3.1.13, `sled` 0.34.7, `redb` 5.0.1, `rocksdb` 0.25.0. MSRVs from the per-version crates.io record. HIGH.
- `object_store-0.14.2.crate`, `s3s-fs-0.17.0.crate`, `opendal-0.59.5.crate` unpacked and read (feature names, `PutMode`, `PutMultipartOptions`, `S3ConditionalPut` default, s3s-fs `put_object`). HIGH.
- `apache/opendal` `core/core/src/types/capability.rs` and `blocking/operator.rs` on `main` (capability field names, blocking operator needs `Handle::try_current`). MEDIUM.
- AWS S3 User Guide, "How to prevent object overwrites with conditional writes" (fetched 2026-12-02); AWS What's New 2024-08 and 2024-11. HIGH.
- tokio docs, `runtime::Handle::block_on` (fetched 2026-12-02). HIGH.
- Probe runs against VersityGW v1.11.0, RustFS 1.0.7, s3s-fs 0.17.0 in OrbStack Docker, 2026-12-02. HIGH (see limits above).
- GitHub API: repo state of `minio/minio` (archived), `localstack/localstack` (archived), `versity/versitygw`, `rustfs/rustfs`, `s3s-project/s3s`, `snu-csl/nvmevirt`, `OpenMPDK/xNVMe`, `MoatLab/FEMU`, `spdk/spdk`, `OpenMPDK/KVSSD`. Docker Hub tag lists. HIGH for dates.
- RustFS `docs/architecture/s3-compatibility-matrix.md`; VersityGW and SeaweedFS issue titles. MEDIUM.
- NVMe, first-hand (HIGH): FEMU `master` docs `hw/femu/docs/modes/kvssd.md`, `modes/csd.md`, `features/cp-slm.md`, `getting-started/requirements.md` and `.github/workflows/container.yml` (HEAD 52b29012f227, 2026-12-02); SPDK `v26.09` `CHANGELOG.md`, `include/spdk/nvme_spec.h`, `test/nvmf/target/kv.sh`, built and run in OrbStack Docker (lane B probe); QEMU `master` `docs/system/devices/nvme.rst` (no KV or CP text); OrbStack VM probe from a privileged container (`/dev/kvm`, `/proc/cpuinfo`, `/proc/config.gz`, `/sys/kernel/kheaders.tar.xz`); crates.io API for `rbpf`, `solana-sbpf`, `nvme-cli-sys`, `libnvme`, `xnvme-sys`.
- NVMe, source read (MEDIUM): `libnvme` `types.h` (CSI values, CP/SLM admin opcodes, KV opcodes), `xNVMe` `libxnvme_spec.h` and README, `nvmevirt` `nvme.h` and README, `CEMU` and `OpenCSD` READMEs, SNIA "NVMe key value standard Q&A", NVM Express press release 2024-01-16 and SNIA SDC slides on Computational Programs (device-defined and downloadable programs, eBPF proposal), OrbStack machines docs, GitHub changelog 2024-04-02 (KVM on 2-vCPU runners).
- Not obtained: the ratified NVMe CP 1.x, SLM 1.x and KV 1.x specification text (PDF not extractable here). Wire-level field layouts above come from FEMU's implementation notes and headers.
- Garage S3 compatibility page (no statement on conditional headers). LOW.

---
*Stack research for: SliceFS v2.5 Storage backends (S3 client, S3 test servers, sync bridge; NVMe KV postponed)*
*Researched: 2026-12-02*
