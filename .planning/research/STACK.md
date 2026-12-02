# Technology Stack

**Domain:** storage-backend abstraction for an existing Rust FUSE dedup file system (SliceFS v2.5 "Storage backends"; stack additions only)
**Researched:** 2026-12-02
**Scope after the owner change of 2026-12-02:** backends are (1) local FS, (2) S3 / object store, (3) in-memory fault mock. NVMe KV is postponed; it has only a short note at the end.
**Confidence:** HIGH for crate versions (crates.io API, 2026-12-02) and for the three server probes (run in Docker, results below). MEDIUM for the NVMe note (source read plus search). LOW items are marked.

Confidence labels: HIGH = checked first-hand (crates.io API, a published `.crate` unpacked, or a probe that I ran). MEDIUM = read in primary docs or source on `main`, not run. LOW = web search only. The `classify-confidence` seam gives LOW for a web search alone and MEDIUM when cross-checked, and I used the same rule.

## Verdict

1. **S3 client: `object_store` 0.14.2** (Apache arrow-rs project), feature `aws` only, behind one cargo feature in one new crate. It is the only candidate where I checked conditional PUT (`PutMode::Create`, `PutMode::Update`), multipart, ranged GET and the retry code together in the published source. Its `ObjectStore` trait is also the closest ready-made shape of "what S3 can do" (no append, no in-place write, no rename, no hole punch), so it is good study material for the trait design.
2. **Sync use: own one multi-thread tokio `Runtime` inside the S3 backend and call `rt.block_on(..)` from the fuser worker threads.** No async runtime leaks into the rest of SliceFS. Details and rules below.
3. **Local S3 test server for CI: VersityGW 1.11.0 (posix backend) as the main one; RustFS 1.0.7 as the second one.** Both passed my conditional-write probe, including a concurrent create race (exactly one winner). **s3s-fs 0.17.0 failed the race (8 winners of 8)**: use it only for fast API smoke tests, never for lock or CAS tests.
4. **Do not use MinIO or LocalStack.** Both upstream repos are archived. Details in "What NOT to Use".
5. **No new crate for local FS, the memory mock, NVMe, or KV emulation.** `PackIo`/`FileIo`/`MemIo` stay the reference for those. The three prototypes share one S3 client, so S3 client choice never decides the abstraction comparison.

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
| `sled` (0.34.7, last release 2024-10-11) | Unmaintained. KV emulation is out of scope now anyway. | Nothing in v2.5 |
| `fjall` 3.1.13, `rocksdb` 0.25.0, `redb` 5.0.1 as "KV backend" | Not needed without the NVMe KV backend; the repo already decided against fjall for the chunk index (second-process open, size). | Nothing in v2.5 |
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

## Future: NVMe KV (postponed by the owner; notes only)

- **Blocker:** every simulator that speaks NVMe KV is a **kernel module or a VM**, not a library. **NVMeVirt** (`snu-csl/nvmevirt`, last commit 2026-11-19, no releases or tags, kernel 5.15+ recommended) is a Linux kernel module that needs kernel headers, a reserved physical-memory range given with the `memmap=` boot parameter (a reboot), and dedicated CPUs. That cannot run in a Docker container on OrbStack (containers share OrbStack's own VM kernel; module building is "possible but not supported" per the OrbStack docs) or on a GitHub-hosted runner (no reboot, no boot parameters). The host here is x86_64 (Docker server `linux/amd64`, kernel `7.2.12-orbstack`), so the Apple-Silicon "no nested KVM" argument does not apply; still, nothing was tested. (MEDIUM)
- **Standard mismatch:** NVMeVirt's KV device uses Samsung-style opcodes (store 0x81, retrieve 0x90, delete 0xA1, iterate 0xB1/0xB2, exist 0xB3), not the ratified NVMe KV Command Set (store 0x01, retrieve 0x02, list 0x06, delete 0x10, exist 0x14; command set identifier 1). (MEDIUM: `nvme.h` on `main` vs `libnvme` and `xNVMe` headers.)
- **Key size:** the standard KV command carries the key inside the command, 16 bytes (SNIA Q&A; the xNVMe command struct has two 64-bit key words). SliceFS IDs are 32-byte BLAKE3. A KV backend needs a key mapping rule (prefix plus collision check, or keys that are not full IDs). (MEDIUM)
- **Others:** QEMU's `nvme` device implements spec 1.4 and no KV or computational commands in its docs (LOW-MEDIUM). FEMU 9.0.1 (2024-06-20, QEMU-based) needs a VM. xNVMe 0.8.1 (2026-11-24) is the active user-space library; it has the KV opcodes in its headers and talks to devices through io_uring passthrough, `/dev/ng*` or SPDK, but it is not a simulator. SPDK v26.09 is active. OpenMPDK/KVSSD has a user-space KV emulator behind the SNIA KV API, but its last release is v1.4.0 (2019) (MEDIUM). No emulator of the NVMe Computational Programs command set was found; the SNIA material is a proposal (LOW). GitHub runners expose `/dev/kvm` for 2-vCPU Linux runners since 2024-04 after a udev rule step (MEDIUM, GitHub changelog), so a QEMU-based lane might be possible later on x86.
- **Recommended later path:** a user-space KV emulation behind the same trait for CI, which the in-memory fault mock already is; NVMeVirt only as a manual lane on a Linux x86 VM or machine with a boot parameter.

## Sources

- crates.io API (2026-12-02): `object_store` 0.14.2, `aws-sdk-s3` 1.163.0, `aws-config` 1.13.4, `opendal` 0.59.5, `s3s` / `s3s-fs` 0.17.0, `rust-s3` 0.39.0, `rusty-s3` 0.12.0, `ureq` 3.5.2, `tokio` 1.54.1, `futures` 0.3.34, `fjall` 3.1.13, `sled` 0.34.7, `redb` 5.0.1, `rocksdb` 0.25.0. MSRVs from the per-version crates.io record. HIGH.
- `object_store-0.14.2.crate`, `s3s-fs-0.17.0.crate`, `opendal-0.59.5.crate` unpacked and read (feature names, `PutMode`, `PutMultipartOptions`, `S3ConditionalPut` default, s3s-fs `put_object`). HIGH.
- `apache/opendal` `core/core/src/types/capability.rs` and `blocking/operator.rs` on `main` (capability field names, blocking operator needs `Handle::try_current`). MEDIUM.
- AWS S3 User Guide, "How to prevent object overwrites with conditional writes" (fetched 2026-12-02); AWS What's New 2024-08 and 2024-11. HIGH.
- tokio docs, `runtime::Handle::block_on` (fetched 2026-12-02). HIGH.
- Probe runs against VersityGW v1.11.0, RustFS 1.0.7, s3s-fs 0.17.0 in OrbStack Docker, 2026-12-02. HIGH (see limits above).
- GitHub API: repo state of `minio/minio` (archived), `localstack/localstack` (archived), `versity/versitygw`, `rustfs/rustfs`, `s3s-project/s3s`, `snu-csl/nvmevirt`, `OpenMPDK/xNVMe`, `MoatLab/FEMU`, `spdk/spdk`, `OpenMPDK/KVSSD`. Docker Hub tag lists. HIGH for dates.
- RustFS `docs/architecture/s3-compatibility-matrix.md`; VersityGW and SeaweedFS issue titles. MEDIUM.
- NVMe: `libnvme` `types.h`, `xNVMe` `libxnvme_spec.h`, `nvmevirt` `nvme.h` and README; SNIA "NVMe key value standard Q&A"; QEMU NVMe emulation docs; OrbStack machines docs; GitHub changelog 2024-04-02 (KVM on 2-vCPU runners). MEDIUM. The ratified KV spec PDF (1.0e) could not be read as text; the opcode and key-size facts come from the headers and the SNIA Q&A.
- Garage S3 compatibility page (no statement on conditional headers). LOW.

---
*Stack research for: SliceFS v2.5 Storage backends (S3 client, S3 test servers, sync bridge; NVMe KV postponed)*
*Researched: 2026-12-02*
