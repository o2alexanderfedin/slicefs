# Feature Research

**Domain:** Storage-backend abstraction for a content-addressed, append-only-pack dedup file system (SliceFS)
**Milestone:** v2.5 "Storage backends"
**Researched:** 2026-12-02
**Overall confidence:** MEDIUM. AWS, R2, GCS, restic, kopia, libgit2, go-datastore, Perkeep and desync claims come from pages fetched this session (tag P). MinIO, Delta, SNIA claims are second-hand (tag S). Some claims were not fetched and are tagged U: do not build on them without a check. Claims about our code come from files read this session (tag C).

## Scope (read first)

Two owner decisions shape this file.

1. **Implementation scope.** NVMe 2.0 is postponed only as an *implementation*. v2.5 builds **local FS, S3 and the in-memory fault mock**. The NVMe KV and Computational Storage *semantics* are modeled now, so the trait does not need a redesign later. `.planning/PROJECT.md` still names four backends and the NVMe simulator; it was not edited here and needs a fix when the milestone is set up.
2. **The stock KV limits are information, not constraints.** The NVMe KV command set has a 16-byte key, an unordered List and no ranged Retrieve (section 1d). The owner's position: with computational storage SliceFS can run its **own store logic on the device**, so these limits do not bind the abstraction. What NVMe adds to the trait is therefore: (a) the trait must be implementable **device-side** (coarse, batchable operations; host-only things such as mmap, host locks and rename are not in the contract or are optional), and (b) an **optional compute/pushdown capability with a host fallback**. Key-size mapping and "no ordered list" are **not** table stakes.

**Confidence seam note:** `classify-confidence` returned LOW for the WebFetch and WebSearch providers, also with `--verified`, because it scores package provenance. So the tiers below are per claim, by source class: P = primary page fetched, S = secondary page or search snippet, U = not fetched, C = our code.

## 1. Capability matrix

### 1a. Write side

| Capability | POSIX Linux (ext4/xfs) | POSIX macOS (APFS) | S3 (AWS general purpose) | S3 variants: MinIO / R2 / GCS | Memory (`MemIo`, C) | NVMe 2.0 KV, stock command set (info) |
|---|---|---|---|---|---|---|
| Create if absent (atomic) | `O_CREAT\|O_EXCL`; our `create`/`create_run` use `create_new` (C). `renameat2 RENAME_NOREPLACE` on ext4 (3.15) and xfs (4.0) [P S16] | same open flag (C); `RENAME_NOREPLACE` equivalent not checked (U) | `If-None-Match: *` on PutObject, CompleteMultipartUpload, CopyObject; 412 if present; 409 if a delete races [P S1] | R2: conditional PutObject, at most one concurrent `If-None-Match:*` wins [P S8]. GCS: `ifGenerationMatch=0` [P S9]. MinIO: lists If-Match and If-None-Match on PutObject [S S10] | `create` must not exist (C) | Store has a Store Option field (bits 15:11 reserved, so bits 10:8 are defined; one is compress). Status **Key Exists (89h) is returned by Store only**, and **KV Key Does Not Exist (87h) by Exist, Retrieve and Store** [P S11]: so Store has a create-only and an update-only mode. Exact bit positions were lost in text extraction: MEDIUM (inferred from the status table) |
| Atomic replace | tmp file + fsync + `rename` + dir fsync: our `write_durable` (C). Rename replaces atomically, no moment with no target [P S16] | same, with `F_FULLFSYNC` (C) | Plain PUT replaces the whole object; a reader sees old or new, never a mix (object_store documents PUT as atomic) [P S31]. Consistent for readers [P S2] | R2/GCS/MinIO: same whole-object PUT (not separately verified) | `write_durable` swaps the whole file (C) | Store and Delete are atomic per key; a Retrieve after power loss returns all of the old or all of the new value, never a mix [P S11, S12]. A value of size 0 is legal: the key exists with no value [P S11] |
| Compare-and-swap | None native. Single writer under `flock`, or rename-based. Our ref and root changes rely on one writer plus a synced log (C) | same | `If-Match: <ETag>` on PutObject, CompleteMultipartUpload, CopyObject; 412 on mismatch; 404 if the object was deleted meanwhile [P S1]. `If-Match` also on DeleteObject (general purpose and directory buckets) [P S6] | R2 supports If-Match on PutObject [P S8]. GCS: generation numbers, `ifGenerationMatch=<n>` also guard deletes [P S9]. MinIO: listed [S S10] | none; add as a mode | No version token or ETag. Only create-only and update-only Store. Reservation opcodes exist (Register, Report, Acquire, Release) [P S13]; how they could serve as a lock: not read (U) |
| Append | `O_APPEND` or positional write at the end; our packs and segments use `write_at` (C) | same | **None** on general purpose buckets. Only S3 Express One Zone directory buckets: `x-amz-write-offset-bytes`, max 10,000 appends, 5 GB per append [P S4] | not found for R2/MinIO/GCS (U). GCS has compose (U) | `write_at` on a growing file (C) | none (whole value only; a program on the device could add it, section 1e) |
| Random write inside an object | `pwrite` (C) | same | **None.** Whole object or multipart parts | none | `write_at` (C) | none |
| Partial (ranged) read | `pread` (C) | same | `Range` GET. R2 documents it [P S8]; AWS page for it not fetched (U) but restic and kopia both rely on it [P S19, S20] | R2 yes [P S8] | `read_at` (C) | Retrieve returns the part of the value that fits the host buffer **from its start**; the completion carries the full value size [P S11]. No offset field was found (MEDIUM). Retrieve Option: one compress-related bit, bits 15:9 reserved [P S11] |
| List with prefix and order | `read_dir`: no order, no prefix; we sort by hex name (C) | same | ListObjectsV2: prefix, `start-after`, lexicographic order, 1,000 keys per page [P S5]. **Directory buckets: no lexicographic order, no `start-after`, prefix must end in `/`** [P S5] | R2: prefix, delimiter, start-after, token supported; order not stated [P S8]. object_store says list order is not guaranteed [P S31] | list of numbers (C) | List from a start key. If that key exists it is returned first; if not, the first key returned is vendor-specific. Order unspecified but constant while no Store, Delete, Format or Sanitize happens. Count = min(keys on device, whole keys that fit the host buffer). **No cursor token**: continue by re-issuing List with the last key (inclusive, so one duplicate) [P S11] |
| Delete | `unlink`; whole file only. Packs: `remove` (C) | same | DeleteObject; bulk DeleteObjects (R2 lists it [P S8]) | same | `remove` (C) | Delete is atomic per key. Delete of a missing key: aborts with KV Key Does Not Exist or completes as if deleted, set by a bit of the Key Value Configuration feature (20h) [P S11] |
| Durable flush and what "acknowledged" means | `fsync` on file; `fsync` on the directory for a new name or rename (we do it: `sync_dir`) (C). Ack of `write` is not durable | `fsync` is not enough: `F_FULLFSYNC` (C). Our segment writer notes 10-20 ms per sync (C) | No barrier verb. The 2xx reply is the acknowledgement of a stored object. How many copies exist: **not fetched** (U) | R2/GCS/MinIO: not fetched (U). ZeroFS says a successful fsync means data is committed to the object store [P S28] | Models two byte sets: current and durable. `sync` makes dirty ranges durable; new names need `sync_dir`; `crash()` drops the rest. A failed sync marks bytes clean, as on Linux (C) | Flush is a KV opcode, defined by the Base spec [P S11, S13]. The KV spec text we extracted has no statement on volatile cache or durability of a Store completion: controller-defined, **unverified** (Base spec Volatile Write Cache, U) |
| Rename | `rename` atomic; the base of our durable publish | same | **None on general purpose buckets** (copy + delete, not atomic; object_store's default `rename` does exactly that) [P S31]. Directory buckets have RenameObject, priced like PUT [P S7] | R2: CopyObject only [P S8] | not present as a verb (replace is `write_durable`) | none (no key rename) |

### 1b. Read side, size, cost, space

| Capability | POSIX Linux | POSIX macOS | S3 (AWS) | S3 variants | Memory | NVMe 2.0 KV, stock command set (info) |
|---|---|---|---|---|---|---|
| Consistency | Local: read-after-write on one host. NFS rename can succeed after a failure reply [P S16] | same | **Strong** read-after-write for PUT, overwrite, DELETE, and strong LIST [P S2] | MinIO and GCS: not fetched (U). R2: conditional ops evaluate against committed state [P S8] | exact | Each command is independent: **no ordering between a Store and a Retrieve of the same key** unless the host waits for completion first [P S11]. List stable only while no writes |
| Max object / value size | file system limit (not fetched); SliceFS cap is 1 TiB (EFBIG) (C: PROJECT.md) | same | 48.8 TiB via multipart; 10,000 parts; part 5 MiB to 5 GiB, last part any size [P S3] | R2 limit not stated on the page fetched [P S8] | RAM | Set per namespace format from a matrix of KV formats: Key Max Length (**at most 16**, longer aborts with Invalid Field), Value Max Length (4-byte field), Max Num Keys (0 = no max indicated) [P S11]. Value up to 4 GB, bounded by MDTS [P S12] |
| Min efficient size | 4 KiB block (`PUNCH_BLOCK`) (C) | 4 KiB (C) | Each request costs money and time: aim for MiB-size objects. Standard-IA bills 128 KB minimum [P S7]. Multipart parts at least 5 MiB [P S3] | similar | none | Small values; each KV format reports a Relative Performance class measured with 4 KiB value reads at queue depth 32 [P S11] |
| Cost per op / latency class | local, microseconds to ms; sync 10-20 ms on macOS (C) | same | GET $0.0004 per 1,000 [P S7]. PUT/LIST price **not on the page fetched**; latency class not fetched (U). Do not quote numbers into the ADR before measuring | R2 pricing not fetched (U) | zero | Device-level; one command per key, so many keys need many commands in flight (no batch command in the spec) [P S11]. Latency not fetched (U) |
| Hole punch / reclaim | `fallocate PUNCH_HOLE\|KEEP_SIZE`: xfs, ext4, btrfs, tmpfs; others fail with EOPNOTSUPP [P S17]; we probe (`can_punch`) (C) | `fcntl F_PUNCHHOLE` is what our code calls (C); which APFS conditions allow it: not checked | **None.** Reclaim = write new packs without dead records, delete old objects. CopyObject resets Express append part count [P S4] | same | `set_no_punch`, `set_fail_punch` knobs (C) | Delete per key frees that pair; no range punch |
| mmap | yes: `map_run` (C) | yes (C) | no | no | `map_run` returns `None` (C) | no |
| Page-size listing cost | n/a | n/a | 1,000 keys per request [P S5] | n/a | n/a | n/a |

### Memory column: the real fault knobs of `MemIo` (C, `crates/chunk-store/src/mem.rs`)

Fail reads (all, after N, once after N), fail syncs (all, next N, after N), fail `write_durable` per kind (next N, after N), fail removes, fail or disable punch, space limit (`set_space_left`), holds that park sync, create, durable write, open, pack read and pack write (`hold_*`, `parked`, `wait_parked`), `crash()` (drops non-durable bytes and names), `flip` (corrupt a byte), read counters and handle counters.

**Gaps against S3 semantics (new knobs the mock needs):** a failed precondition (412), a delete racing a conditional put (409/404), an abandoned multipart upload, a list page boundary, a transient error with retry, "ack = durable" mode (no dirty set), a fence lost to another writer, and per-op latency. The current dirty/durable model does not fit S3, where there is no volatile window.

### 1c. Existence checks and batching (added rows)

| Capability | POSIX | S3 (AWS) | S3 variants | Memory | NVMe KV stock command set |
|---|---|---|---|---|---|
| Exists (one key) | `stat` / `open` (C) | HEAD object (one request); `If-None-Match` on put also tests it [P S1] | same | `exists` (C) | Exist command; status 00h = key exists, KV Key Does Not Exist (87h) otherwise [P S11] |
| Exists for many keys | N syscalls | No batch HEAD on the pages read (U). A prefix LIST is the bulk probe [P S5]. Bulk delete exists (R2 lists DeleteObjects [P S8]) | same | loop | One Exist per key; the host keeps many in flight (each command is independent, no ordering [P S11]); no batch command in the spec |
| Bulk delete | N unlinks | DeleteObjects (see R2 [P S8]) | same | loop | One Delete per key |
| Cost model | syscall, microseconds | per request, money and tens of ms (latency U) | same | zero | per command, queue depth matters; 4 KiB reads at QD32 define the performance class [P S11] |

Reading: on S3 and on a device, the cost is per request, not per byte, so **coarse and batchable verbs** (`exists_many`, `get_ranges`, `delete_many`) matter on both. This is why they are table stakes below, independent of NVMe.

### 1d. NVMe KV command set: facts kept as information

| Fact | Value | Source |
|---|---|---|
| Commands | Store, Retrieve, List, Delete, Exist, Flush, plus reservation commands | [P S13] |
| Key size | at most 16 bytes; set per KV format at namespace format time; longer aborts with Invalid Field; key travels in command dwords 2, 3, 14, 15 | [P S11] |
| Our key | `ObjectKey` = tag byte + BLAKE3-256 digest = 33 bytes (C: `slicefs-traits/src/key.rs`) | C |
| Value size | Key Max Length, Value Max Length (4-byte field), Max Num Keys per KV format; 4 GB class, bounded by MDTS | [P S11, S12] |
| Atomicity | Store and Delete atomic per key; all-old-or-all-new after power loss | [P S11, S12] |
| Ordering | No ordering between commands, also on the same key; host enforces it | [P S11] |
| List | start key, no cursor, unspecified but stable order, count limited by host buffer | [P S11] |
| Retrieve | value from its start up to the host buffer; completion returns the full size | [P S11] |
| Flush | KV opcode; semantics from the Base spec; KV text has no cache statement | [P S11, S13] |
| Compression | optional controller feature, outside the KV spec; Store and Retrieve have a bit for it | [P S11] |
| Host access on Linux | passthrough only (io_uring `OP_URING_CMD`, `NVME_IOCTL_IO64_CMD`) | [P S14] |
| Other | SNIA KV Storage API sits above the command set (U, PDF unreadable) | [S S15] |

**Owner decision on how to use these facts:** they describe the *stock* device behavior. They do not limit the trait, because the device can run SliceFS's own store logic as a computational program (section 1e). So: no key mapping, no ordered-list workaround and no "device KV replaces our index" idea is built into the contract. If a stock-KV backend is ever built, it maps ids to keys and walks List itself behind the trait.

### 1e. NVMe Computational Programs and Subsystem Local Memory

**What the specs are.** Two I/O command sets, released January 2024 with NVMe 2.0 family updates: the **Computational Programs Command Set** (TP4091; Revision 1.0, listed in the 2.1 changes document) and the **Subsystem Local Memory (SLM) Command Set** (TP4131, renamed from "Controller Local Memory"; Revision 1.0a, August 2024; a later 1.1 is the target of the UNH test plan) [S S33, S34, S35]. I read the SLM 1.0a text itself; for Computational Programs I could not find the spec PDF, so its commands come from the UNH-IOL conformance plan for CP 1.0 and from SNIA slides. Treat the details as MEDIUM.

| Item | What it is | Source |
|---|---|---|
| Compute namespace | Namespace that uses the Computational Programs command set | [P S36] |
| Memory namespace | Namespace that uses the SLM command set: **volatile**, byte-addressable memory inside the NVM subsystem | [P S36] |
| SLM commands | Memory Read, Memory Write, Memory Fill, Memory Copy | [P S36] |
| Who can touch SLM | SLM commands; programs of a compute namespace; the **Copy command of an I/O command set that has logical blocks** (so block namespaces move data in and out of SLM). The KV command set has keys, not logical blocks, so no Copy path to SLM was found for it (MEDIUM, inferred) | [P S36] |
| Memory semantics | No atomicity or survival at power fail; Flush has no effect on memory namespaces; I/O command writes atomic at dword level, compute accesses at byte level; overlapping access from two namespaces at once is indeterminate and the host must prevent it | [P S36] |
| CP commands | **Execute Program** (program chosen by Program Index PIND, runs on data in given Memory Range Sets with parameters); **Memory Range Set Management** (create and delete sets of ranges in memory namespaces; limits on ranges, sets and overlaps); **Program Activation Management** (activate or deactivate by PIND; mandatory; activation state is not kept over a power cycle; a limit on active programs); **Load Program** (downloadable programs; unload) | [S S37] |
| CP discovery | Log pages: Program List (82h), Downloadable Program Types List (83h; may report no types), Memory Range Set List (84h) | [S S37] |
| Program kinds | **Device-defined** (set at manufacture; slides name compression and encryption as examples) and **downloadable** (a type from the Downloadable Program Types list). Sanitize removes downloaded programs, not device-defined ones. Whether eBPF, hash or KV program types are defined: **not found** | [S S37, S38] |
| Flush on compute namespace | no effect | [S S37] |

**Consequences for the abstraction (design judgment, not spec text):**

- A program is a vendor-specific, runtime-discovered black box: there is no portable catalogue of programs. So offload can only be an **optional capability probed at runtime**, with the existing host code as the fallback.
- A device that runs our own store logic would present the same trait; the contract must therefore be **coarse and batchable**, and must not require host-only mechanisms.
- Data for a program has to sit in SLM, which is volatile: results and live sets are scratch, never the source of truth. Durable state stays in the namespace; the host (or the device store logic) publishes it.

**What SliceFS work a program could take** (fit is a judgment from our code; none of it is in a spec):

| SliceFS work | Offload shape | Data moved | Value | Host fallback (today) |
|---|---|---|---|---|
| **Batch exists** (ingest dedup lookup, `exists_many`) | one command, N ids in, bitmap out; with a device-side index also removes the host lookup | ids in (33 B each), bitmap out | HIGH. Also useful on S3 (fewer requests) | `index.rs` lookups through runs (`map_run`/`read_at`) |
| **GC scan and filter** (find dead records per pack) | device reads `.idx`, tests each id against the mark set, returns dead ranges | mark set into SLM (exact-mark vector or bloom, size limit applies), ranges out | HIGH for large stores (GC reads every `.idx`) | `gc/` and `mark.rs` host scan |
| **Compaction copy** (move live records into a new pack) | device-internal copy of ranges from old packs into a new object; no bytes cross the host link | list of ranges in | HIGH. S3 analogue: copy of byte ranges inside the store (UploadPartCopy supports ranges, R2 notes it [P S8]; AWS page not read, U; parts must be at least 5 MiB [P S3]) | read old pack ranges, write new pack |
| **Hash verify** (scrub, rehash check) | device reads objects, computes BLAKE3-256, returns ids that do not match | object ranges stay on device | MEDIUM-HIGH: scrub reads the whole store. Needs a BLAKE3 program; device-defined examples are compression and encryption, so a downloadable program is likely required | `scrub.rs` reads and hashes on the host |
| **Decompress** (zstd per stored object) | device returns plain bytes | plain bytes are larger than stored bytes | LOW for reads (more bytes cross the link). Compaction copies do not need it. Needs a zstd program | host zstd |
| **Chunking** (FastCDC) | device cuts and hashes incoming data | data comes from the host anyway | LOW: dedup is best when the host hashes first and sends only new chunks | host FastCDC + BLAKE3 |
| **Index lookup, own store logic on device** | the whole object/index/list logic as a downloadable program | per call | Owner's direction; implementation deferred | the host backends |

**Trait implication:** one capability set, for example `{exists_many, scan_filter, copy_ranges, verify_hash}`, each with the same result shape as the host code, a size limit (SLM size, max ranges), and an error `Unsupported`/`Failed` that makes the caller run the host path. The mock backend implements the same ops in memory so the fallback and mismatch paths are tested in CI. A sampled host re-check of device results is advised (a device bug must not delete live data in GC).

## 2. How other systems shape the interface

| System | Interface shape | Level | Refs, locks, control | Lesson for SliceFS |
|---|---|---|---|---|
| **restic** (P S18, S19) | `Save`, `Load(length, offset)`, `Stat`, `List(type)`, `Remove`; `Properties{Connections, HasAtomicReplace, HasFlakyErrors}`; typed namespaces config, data, index, keys, locks, snapshots | Object | Locks are ordinary files in `locks/`; stale after 30 min; no CAS used. Files are write-once, never modified; write order pack, then index, then snapshot | Capability flags are a few booleans, not a matrix. Write-once objects plus ordering rules need no append or CAS. The tiny `HasAtomicReplace` flag is the model for our capability query |
| **rustic** (P S21) | `ReadBackend`: `list_with_size`, `read_full`, `read_partial`, `warm_up`; `WriteBackend`: `create`, `write_bytes`, `remove`; `FileType` of 5 kinds with a `cacheable` flag; `RepositoryBackends` with an optional hot repo; built on OpenDAL, local, REST, rclone | Object | Same layout as restic | Typed file kinds let the cache and hot/cold split decide by kind. Cold-storage warm-up is part of the read side |
| **kopia** (P S20) | `PutBlob`, `GetBlob(offset, length)`, `GetMetadata`, `DeleteBlob`, `ListBlobs(prefix)`, `FlushCaches`, `GetCapacity`; `PutOptions{DoNotRecreate, retention, set mod time}` | Blob | Format and manifests are blobs. **Doc comment states the demands:** read-after-write for `GetBlob` and `ListBlobs`, `PutBlob` atomic, timestamps never move back | The best precedent: write the consistency demands into the trait doc, then each backend must prove them. `DoNotRecreate` is create-if-absent |
| **borg / borgstore** (P S22) | borgstore: string keys with a namespace (`data/...`), store, load (partial loads), delete, list, move, soft delete, defrag; backends posixfs, sftp, REST, S3/B2, rclone. README: API unstable | Object (KV) | Quotas and permissions only on posixfs (REST server enforces its own) | Borg left its own segment-file repository for a key/value store: same direction as this milestone. Classic borg internals and bupstash: **not researched** (U) |
| **casync / desync** (P S30 for desync) | `GetChunk`, `HasChunk`; `WriteStore.StoreChunk`; `PruneStore.Prune(set of ids)`; separate `IndexStore` for named indexes. casync itself not fetched | Chunk | Index files (`.caibx`) live apart from chunks | The smallest possible chunk interface. GC by passing the live set is how our mark-and-sweep would call a remote store |
| **git, libgit2** (P S23, S24) | Two plug-in points. ODB backend: `read`, `read_prefix`, `read_header`, `write`, `writestream`, `readstream`, `exists`, `refresh`, `foreach`, `writepack`, `freshen`. Refdb backend: `exists`, `lookup`, `iterator`, `write(ref, force, old, old_target)`, `rename`, `del`, `lock`, `unlock`, `compress`, reflog calls | Object **and** separate ref store | `write` carries the expected old value (CAS built into the call). `lock`/`unlock` optional. `freshen` touches an existing object so GC grace works | **The strongest precedent: split chunk/pack store from root/ref store.** Put the expected-old value into the publish call itself. `refresh` is the cache-reload hook for stores that change under you |
| **Perkeep** (P S26) | `Fetch`, `ReceiveBlob`, `StatBlobs`, `EnumerateBlobs(after, limit)` sorted, `RemoveBlobs`; extras `BlobStreamer`, `WholeRefFetcher`, `Generationer` | Blob | Index is separate and rebuildable. Rule: no blob visible to Stat, Enumerate or Fetch before it is durable | Cursor-style list (`after`, `limit`) fits S3 `start-after`. "Durable before visible" is the exact S3 ack rule; state it in our trait |
| **IPFS go-datastore** (P S25) | `Put`, `Get`, `Has`, `GetSize`, `Query`, `Delete` (missing key is no error), **`Sync(prefix)`**, `Batch`, `Txn`, `PersistentDatastore.DiskUsage` | KV | none | A scoped, explicit barrier verb exists in this API. `Has` and `GetSize` are named cheaper than `Get`: keep `exists` and `len` as verbs. The blockstore layer on top: not fetched (U) |
| **ZeroFS** (P S28) | 32 KiB extents, compressed and encrypted, packed into immutable segments up to 256 MiB; metadata as an LSM with SSTs and a manifest in the same bucket; fsync over 9P returns after commit to the object store; needs conditional put for writer fencing (Redis fallback) | Segment objects | Fencing by writer epoch with conditional writes | Big immutable segments plus one small fenced manifest. Whether SlateDB is the engine: **not confirmed** by the README or site |
| **SlateDB** (P S27) | LSM on object storage: WAL, SSTs, a manifest that records SST locations and the WAL start; manifest changes written atomically | Object | Manifest CAS and fencing: **not confirmed** (RFC 0001 not fetched) | Same shape: immutable data, tiny atomically changed manifest |
| **JuiceFS** (P S29) | Files split into 64 MiB chunks, slices, blocks up to 4 MiB; blocks are objects under `chunks/`; metadata is in Redis/TiKV/SQL engines | Block objects plus separate metadata engine | Metadata engine holds locks and sessions | Data blocks are plain objects; all mutable state sits in a separate transactional store. The object interface it needs is not listed on the page |
| **Delta Lake** (S S32) | Commit = new numbered log object created only if absent. S3 lacked put-if-absent, so a DynamoDB LogStore was used; conditional writes now replace it (blog report, unverified) | Object plus log store | Log store is the one component with atomic create | Maps to our root log on S3: the commit is `create-if-absent` of the next sequence-numbered object |
| **object_store (Rust)** (P S31) | `put_opts` (atomic), `put_multipart_opts`, `get_opts` and ranges, `delete_stream`, `list` (order not guaranteed), `list_with_offset`, `list_with_delimiter`, `copy_opts`, `rename_opts` (default copy then delete) | Object | none | A ready Rust S3 client that covers the object-level half. It has no append, no positional write, no fsync, no hole punch. OpenDAL's capability struct: page failed to load (U) |

**Pattern across the survey:** every mature system with an S3 backend uses object-level verbs (put, ranged get, list by prefix or after, delete), keeps mutable pointers in a small separate place (git refdb, Delta log, SlateDB manifest, JuiceFS metadata engine), and gets by with a few capability flags. None puts positional write, mmap or rename in the portable interface.

## 3. Feature Landscape for the SliceFS abstraction

### Table Stakes (the abstraction MUST express)

| Feature | Why needed | Complexity | Dependencies on existing code |
|---|---|---|---|
| **Immutable object put, create-if-absent, durable on return** (sealed pack, `.idx`, `.run`, commit objects) | Content-addressed data is write-once; restic and kopia work on exactly this | MEDIUM | `PackIo::write_durable`, `write_durable_parts` (streaming source, no whole file in RAM), `create`, `create_run` |
| **Durable atomic publish of one small mutable pointer with an expected-old version** (root head, `MANIFEST`, `TRUST`, store header) | Heart of crash safety. Local: tmp + fsync + rename + dir fsync. S3: `If-Match` PutObject, or create-if-absent of the next numbered object. The trait must return an opaque version token (never ETag or inode) | HIGH | `write_durable(Manifest/Trust)`; `segment/switch.rs` (tmp, rename, dir sync, leftover `.seg.tmp` cleanup) (C); git refdb `write(old)` is the model |
| **Ranged read of an object, and its length without a read** | Every chunk read is `read_at`; `.idx` is read in windows (#207) | LOW | `PackRead::read_at`, `read_part`, `file_len`. Keep `read` (whole file) only for small control objects with a size bound, so no whole file in RAM |
| **List by prefix, with a cursor, order not assumed** | GC, recovery, `list` of packs and runs, segment replay | LOW | `list`, `list_runs`; segment loaders sort by id. Keep fixed-width hex names (`{num:016x}`) so lexicographic order equals numeric order; sort client-side anyway (directory buckets are unordered) |
| **Idempotent delete; delete after durable replacement** | GC removes whole packs; restic order "index first, then pack" | LOW | `remove`; online GC; trait doc: missing object is not an error |
| **Durable log append with a clear ack** | The write log gives `fsync` its meaning. Local: positional write + sync on the live segment. S3 has no append outside Express directory buckets [P S4], so the portable form is "an open log segment that is sealed as one object per group commit" | HIGH | `metadata/src/segment/writer.rs` (write-behind second handle, `sync_data`/`sync_all`), `wal/mod.rs` (`sync_all` on file and dir), #170 bounded unsynced amount. This is where the three prototypes will differ most |
| **Active-pack write path that works with a growing, unsealed object** | Reads of fresh chunks must hit data not yet published; a pack is sealed before it is a remote object | HIGH | `PackFile` (`write_at`, `set_len`, `sync`, `sync_handle`, `writer`, `note_written`, `sync_soon`, `write_wait`), multi-writer positional writes from v2.2. Portable form: append to a pack stream, `seal()` publishes; read-your-writes from a local buffer |
| **Single-writer exclusion with a fence token** | One writer per store/root; a stale writer must not publish | HIGH | `metadata/src/mount_lock.rs` (C: exists-check then write, not `O_EXCL`; dirty-mount detection triggers replay), root lock per root, `ctl/server.lock` `flock`. S3: conditional put of a lease/epoch object (ZeroFS fences this way [P S28]) |
| **Capability query** | GC picks punch or rewrite; lookups pick mmap or `read_at`; publish picks rename or CAS | LOW | `can_punch`, `map_run -> Option<RunMap>` already return optional answers. Add: atomic-replace, conditional-put, append, ordered-list, max object size, min efficient size |
| **Error kinds** | NotFound, AlreadyExists, PreconditionFailed, Unsupported, Transient (retry), Permanent | LOW-MEDIUM | `retry.rs` exists; `Unsupported` already used for punch |
| **Fault mock runs the same trait, with a crash model per backend class** | The project is crash-tested; the mock is the proof for S3 semantics too | MEDIUM | `MemIo` (751 lines, C). Add S3-like modes (see section 1 gap list). Needs "ack = durable" and "dirty window" as two selectable models |
| **Exists / size as separate cheap verbs** | HEAD is cheaper than GET (go-datastore `Has`, `GetSize`) | LOW | `exists`, `file_len` |
| **Coarse, batchable verbs: `exists_many`, `get_ranges`, `delete_many`, list with cursor** | Cost per request on S3 and per command on a device; a per-chunk call loop is the slow path on both | MEDIUM | Today: one `read_at` per chunk, one `remove` per pack; ingest and GC call per id. Needs a batch shape that a local backend can loop over |
| **Contract states observable semantics only; host-only mechanisms are optional capabilities** | A device-side store (computational storage) must be able to implement the trait. Required: atomic publish, ack = durable, ranged read, list, delete. Optional: mmap, positional write, host lock/`flock`, rename, directory sync, hole punch | MEDIUM | `map_run`, `can_punch`, `PackFile` extras, `sync_dir`, `flock` in `ctl.rs` are the existing host-only items; each becomes an optional capability with a portable fallback |
| **Optional compute/pushdown capability with a host fallback** | Same ops, same result, run near the data when the backend offers them (see section 1e). Never needed for correctness | MEDIUM | Capability probe at open; `Unsupported`/`Failed` falls back to `index.rs`, `gc/`, `scrub.rs` host code; the mock implements the ops so fallback is tested |

### Differentiators (v2.5 scope)

| Feature | Value | Complexity | Notes |
|---|---|---|---|
| **Capability-driven behavior instead of backend `if`s** | One GC and one index path run on every backend | MEDIUM | Extends `can_punch`; restic `HasAtomicReplace` is the precedent |
| **Opaque version token in publish and in fence** | CAS root head on S3; lays the ground for #92 several mounts | MEDIUM | Local version can be (inode generation, mtime, len) or a counter in the log |
| **Streaming upload with bounded memory** | Keeps "no whole file in RAM" on S3: multipart with 5 MiB or larger parts, 10,000 part cap [P S3] | MEDIUM-HIGH | At 10,000 parts, pack size or part size sets the max pack. Decide part size from the pack size |
| **Read coalescing and a local block cache for object stores** | A ranged GET per 8 KiB chunk costs one request each (GET $0.0004 per 1,000 [P S7]); neighbours in one pack are read together | MEDIUM-HIGH | rustic `cacheable` flag and ZeroFS tiers are the precedent. Needed for any S3 bench to look sane; not a trait verb, but the trait must allow batch ranged reads |
| **Backend-independent crash oracle** | Same crash tests prove S3-style semantics on the mock | MEDIUM | Extends the existing ref-actor crash tests |
| **Typed object kinds with a cacheable flag** | Cache and hot/cold policy by kind (pack vs idx vs run vs log) | LOW | `Kind` enum already exists (`Pack`, `Idx`, `Run`, `Manifest`, `Trust`) |

### Deferred (not in v2.5; recorded so they are not lost)

| Item | Why deferred |
|---|---|
| NVMe **implementation**: simulator choice, the NVMe backend, device-side store logic as downloadable programs, real offload programs (hash, scan/filter, copy) | Owner postponed the implementation. The trait hooks for it (batchable verbs, optional host-only items, optional pushdown with fallback) are table stakes now. Stock KV key/list limits are information only |
| S3 Express append for the write log | Directory buckets only, 10,000 append cap, unordered list [P S4, S5]; a later optimisation on top of the portable log form |
| Hot/cold repositories and warm-up (rustic) | No cold tier in scope |
| Several mounts of one store (#92) | Needs the fence token first |
| R2, MinIO, GCS verification run | Check on a real endpoint in the S3 prototype; docs are second-hand for MinIO |

### Anti-Features and non-portable features

mmap, rename and positional write are all in use today and the milestone gate is "no bench loss". They are therefore **not in the portable trait, but kept as optional local capabilities**, not forbidden.

| Item | Status | Reason | What to do |
|---|---|---|---|
| mmap of runs (`map_run`) | Optional local capability; `Option` stays | Measured gain on local FS (17-05 spike, per `pack_io.rs`); S3 has no mmap | Keep returning `None` on memory and S3; lookups fall back to `read_at` |
| `rename` | Not a trait verb | S3 general purpose has none; copy + delete is not atomic [P S31] | Expose "publish" (atomic replace with expected version); the local backend does tmp + rename inside |
| `write_at` / `set_len` into a live object | Local capability only | S3 cannot do it; the portable form is append + seal | Keep positional writers (`PackWrite`, `writer`) on the local active-pack extension so write scaling from v2.2 is not lost |
| Exposing S3 words (ETag, multipart, storage class) in the trait | No | Leaks; MinIO/R2/GCS differ (GCS has generation, not ETag [P S9]) | Opaque `Version`; backend hides multipart |
| Read-modify-write PUT to fake append | No | O(object) cost per append; breaks bounded memory | Group commit into sealed objects |
| Relying on list order | No | Directory buckets are unordered [P S5]; object_store warns too [P S31] | Sort client-side; fixed-width names |
| Clock-only leases | No | Stale writer can still publish | Lease plus fence token on every publish |
| Whole-object `read()` for big objects | No | Violates "no whole file in RAM" | `read_part` windows; whole read only for small control files |
| Correctness that depends on a pushdown program | No | Programs are vendor-specific, runtime-discovered, volatile SLM scratch; a device bug could mark live data dead | Pushdown is advice with a host fallback and a sampled host re-check |
| Stock-KV limits (16-byte key, unordered list) written into the trait | No | Owner decision: the device can run our own store logic, so these are not contract limits | A stock-KV backend, if ever built, hides them behind the trait |

### Scratch, temp and control files: keep out of the remote trait

| File family | Recommendation | Reason |
|---|---|---|
| `gc-tmp`, `extsort` temp dirs (`extsort.rs`, `gc/mod.rs`) | Local scratch seam, not the storage trait | Machine-local, never needs durability, may be large; remote round-trips would add cost for no gain. Give the mock a way to fail them |
| `ctl/` request spool and `server.lock` (`ctl.rs`: rename claim, `flock`) | Host-local always | It is IPC to the mount daemon on this host; even with an S3 store the mount runs here |
| `mount.lock` | Becomes the writer exclusion (above) | Across hosts it needs a fence; locally it can stay a file. Today it is an exists-check then write, which is racy: fix with `create_new` or a fence |
| Punch probe file | Local capability probe | Only for backends with `punch` |

The milestone text says the prototypes cover "temp and control files". Research advice: the prototypes should show the **split** (storage trait vs local host seam) and score it, rather than force these through the object interface.

## Feature Dependencies

```
Capability query ──requires──> error kinds (Unsupported)
Pushdown op ──requires──> Capability query + host fallback + batchable verbs
Device-implementable trait ──requires──> host-only items marked optional
Atomic publish with version ──requires──> opaque Version token
Writer fence ──requires──> Atomic publish with version (S3: conditional put)
Durable log append ──requires──> Atomic publish (seal) + ack rule ("durable before visible")
Active-pack path ──requires──> Immutable object put + streaming upload
Streaming upload ──requires──> capability: max object size, min part size
GC on object store ──requires──> list + delete + Ranged read; replaces punch with pack rewrite
Read coalescing ──enhances──> Ranged read
Crash oracle on mock ──requires──> mock ack model per backend class
Several mounts (#92, later) ──requires──> Writer fence
```

### Dependency notes

- Publish before log: the log's seal on S3 is the same primitive as the root publish, so build and measure publish first.
- GC without punch: `can_punch() == false` already makes GC keep dead records and compact; on S3 this becomes the only path, so compaction cost and pack size matter earlier than on local FS.
- Direct `std::fs` use outside `PackIo` (C): `metadata/src/segment/{writer,reader,switch}.rs`, `metadata/src/wal/*`, `metadata/src/mount_lock.rs`, `metadata/src/gc/mod.rs` (gc-tmp), `chunk-store/src/extsort.rs`, `slicefs-cli/src/{ctl,header,seed,gc,scrub,stats,roots,...}.rs` (not audited line by line). Metadata nodes already go through `ChunkStore` (`metadata/src/store_io.rs`), so the prolly maps are already behind `PackIo`. `cas-local` is dead v1 code.

## MVP Definition (for the prototypes and the ADR)

### Every prototype must show

- [ ] Immutable put, ranged read, list with cursor, delete on local FS, S3 and the mock
- [ ] Atomic publish with expected version, on all three (rename on local, `If-Match` or create-if-absent on S3)
- [ ] Log append with an explicit ack rule and seal, on all three
- [ ] Writer fence on S3 and locally
- [ ] Capability query that drives GC (punch vs rewrite) and the lookup path (mmap vs `read_at`)
- [ ] Batch verbs (`exists_many`, `get_ranges`) on all three backends
- [ ] One pushdown op (suggest `exists_many` or `copy_ranges`) done by the mock with a host fallback path, to prove the hook
- [ ] Mock with a dirty/durable model and an ack = durable model, plus 412/409 faults

### Score on (from the milestone gate)

- Bench numbers (local FS no loss; S3 requests per commit and per GB read)
- Backend fit (how many `Unsupported` or emulations per backend)
- Crash semantics (can the mock prove what S3 promises)
- Code impact (lines moved; direct `std::fs` sites removed)

### Defer

- Read cache tuning, hot/cold, Express append, the NVMe backend and real offload programs.

## Feature Prioritization Matrix

| Feature | Value | Cost | Priority |
|---|---|---|---|
| Immutable put / ranged read / list / delete | HIGH | LOW | P1 |
| Atomic publish with version | HIGH | HIGH | P1 |
| Durable log append and seal | HIGH | HIGH | P1 |
| Writer fence | HIGH | HIGH | P1 |
| Capability query, error kinds | HIGH | LOW | P1 |
| Batchable verbs (`exists_many`, `get_ranges`, `delete_many`) | HIGH | MEDIUM | P1 |
| Host-only items optional in the contract (device-implementable trait) | HIGH | MEDIUM | P1 |
| Optional pushdown capability with host fallback (trait hooks and mock) | MEDIUM | MEDIUM | P1 (hooks), P3 (real programs) |
| Mock with S3 fault modes | HIGH | MEDIUM | P1 |
| Active-pack path (append + seal, local positional extension) | HIGH | HIGH | P1 |
| Streaming upload, bounded memory | MEDIUM | MEDIUM | P2 |
| Read coalescing and cache | MEDIUM | MEDIUM | P2 |
| Typed kinds with cache flag | LOW | LOW | P2 |
| Express append, hot/cold, NVMe backend, real offload programs | LOW now | HIGH | P3 |

## Open points (flag for phase research)

- Latency and PUT/LIST price of S3: not fetched; measure in the S3 prototype.
- Directory fsync rules on Linux for the exact crash order we rely on: our code does it; no man page fetched for it.
- APFS conditions for `F_PUNCHHOLE`: our code calls it with a probe; no vendor page read.
- MinIO and GCS consistency statements, R2 list order and size limits.
- SlateDB manifest CAS and fencing details (RFC 0001), whether ZeroFS uses SlateDB.
- NVMe KV Store option bit positions, Retrieve offset, durability of a Store completion without Flush: re-read spec 1.0e (tables were lost in text extraction) when the milestone opens.
- Computational Programs 1.0 spec PDF itself (command fields, program types such as eBPF, limits, `MAXACT`): not found; the details here come from the UNH-IOL conformance plan and SNIA slides. Read the spec before any program design.
- Whether any vendor ships downloadable program types, and which simulator can run CP/SLM: not researched (implementation is postponed).
- AWS UploadPartCopy ranges and a batch-HEAD equivalent: not fetched.
- Classic borg, bupstash, casync, IPFS blockstore, and OpenDAL `Capability` fields: not covered.

## Sources

Tags: P = fetched this session, S = search snippet or second-hand, C = SliceFS code.

- S1 AWS, conditional writes: https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html (P)
- S2 AWS, S3 strong consistency: https://aws.amazon.com/s3/consistency/ (P)
- S3 AWS, multipart limits: https://docs.aws.amazon.com/AmazonS3/latest/userguide/qfacts.html (P)
- S4 AWS, append to objects in directory buckets: https://docs.aws.amazon.com/AmazonS3/latest/userguide/directory-buckets-objects-append.html (P)
- S5 AWS, ListObjectsV2: https://docs.aws.amazon.com/AmazonS3/latest/API/API_ListObjectsV2.html (P)
- S6 AWS, DeleteObject: https://docs.aws.amazon.com/AmazonS3/latest/API/API_DeleteObject.html (P)
- S7 AWS, S3 pricing (partial: GET price, 128 KB IA minimum, RenameObject exists): https://aws.amazon.com/s3/pricing/ (P)
- S8 Cloudflare R2, S3 API support: https://developers.cloudflare.com/r2/api/s3/api/ (P)
- S9 Google Cloud Storage, request preconditions: https://docs.cloud.google.com/storage/docs/request-preconditions (P)
- S10 MinIO conditional writes: https://www.min.io/blog/leading-the-way-minios-conditional-write-feature-for-modern-data-workloads and https://docs.min.io/aistor/developers/s3-api-compatibility/ (S; the blog claim that AWS lacks If-Match is wrong, see S1)
- S11 NVMe Key Value Command Set Specification 1.0e (2024-07-01), text extracted locally (key size 16 B, atomic Store and Delete, List order, Retrieve): https://nvmexpress.org/wp-content/uploads/NVM-Express-Key-Value-Command-Set-Specification-1.0e-2024.07.01-Ratified.pdf (P, partial: tables lost)
- S12 SNIA, NVMe KV standard Q&A: https://snia.org/blog/2020/nvme-key-value-standard-qa (P)
- S13 libnvme KV opcodes: https://man.archlinux.org/man/nvme_kv_opcode-libnvme3.2.en (P)
- S14 linux-nvme list, KV via passthrough: https://lists.infradead.org/pipermail/linux-nvme/2023-August/041702.html (P)
- S15 SNIA Key Value Storage API v1.0/1.1 and standard (List returns keys from a start key in no sorted order): https://www.snia.org/sites/default/files/technical-work/kvsapi/release/SNIA-Key-Value-Storage-API-v1.0.pdf (S, PDF not readable)
- S16 man7 rename(2): https://man7.org/linux/man-pages/man2/rename.2.html (P)
- S17 man7 fallocate(2): https://man7.org/linux/man-pages/man2/fallocate.2.html (P)
- S18 restic, repository design: https://restic.readthedocs.io/en/stable/100_references.html (P)
- S19 restic `Backend` interface: https://raw.githubusercontent.com/restic/restic/master/internal/backend/backend.go (P)
- S20 kopia `blob.Storage`: https://raw.githubusercontent.com/kopia/kopia/master/repo/blob/storage.go (P)
- S21 rustic_core backend traits: https://raw.githubusercontent.com/rustic-rs/rustic_core/main/crates/core/src/backend.rs and https://raw.githubusercontent.com/rustic-rs/rustic_core/main/crates/backend/src/lib.rs (P)
- S22 borgstore: https://github.com/borgbackup/borgstore (P, README only)
- S23 libgit2 ODB backend: https://raw.githubusercontent.com/libgit2/libgit2/main/include/git2/sys/odb_backend.h (P)
- S24 libgit2 refdb backend: https://raw.githubusercontent.com/libgit2/libgit2/main/include/git2/sys/refdb_backend.h (P)
- S25 go-datastore: https://raw.githubusercontent.com/ipfs/go-datastore/master/datastore.go (P)
- S26 Perkeep blobserver: https://raw.githubusercontent.com/perkeep/perkeep/master/pkg/blobserver/interface.go (P)
- S27 SlateDB design overview: https://slatedb.io/docs/design/overview/ (P, partial)
- S28 ZeroFS: https://www.zerofs.net/ and https://github.com/Barre/ZeroFS (P)
- S29 JuiceFS architecture: https://juicefs.com/docs/community/architecture/ (P)
- S30 desync store interfaces: https://raw.githubusercontent.com/folbricht/desync/master/store.go (P)
- S31 Rust `object_store` trait: https://docs.rs/object_store/latest/object_store/trait.ObjectStore.html (P)
- S32 Delta Lake on S3 (LogStore, put-if-absent): https://delta.io/blog/2022-05-18-multi-cluster-writes-to-delta-lake-storage-in-s3/ and https://docs.delta.io/delta-storage/ (S)
- S33 NVMe computational storage release (Computational Programs and SLM command sets, 2024-01-16): https://nvmexpress.org/?p=19435 (P, press release; details thin)
- S34 NVMe 2.1 changes (lists Computational Programs Command Set Specification 1.0): https://nvmexpress.org/wp-content/uploads/NVM-Express-Revision-2.1-Changes-09_05_24.pdf (S, via search)
- S35 SNIA, NVMe computational storage standards (TP4091, TP4131, device-defined vs downloadable, command list): https://snia.org/sites/default/files/2025-05/SNIA-SDC23-Malone-Martin-NVMe-Computational-Storage-Standards.pdf and https://www.snia.org/sites/default/files/PM-Summit/2022/PMCS22-Bates-Malone-NVMe-Computational-Storage-Update-on-Standard.pdf (S, snippets; the first PDF is encrypted)
- S36 NVMe Subsystem Local Memory Specification 1.0a (2024-08-01), text extracted locally: https://nvmexpress.org/wp-content/uploads/NVM-Express-Subsystem-Local-Memory-Specification-1.0a-2024.08.01-Ratified.pdf (P)
- S37 UNH-IOL Computational Programs conformance plan v24.0, target spec CP 1.0 (command and log page names, activation and sanitize behavior), text extracted locally: https://www.iol.unh.edu/sites/default/files/testsuites/nvme/v24/UNH-IOL_Computational_Programs_Conformance_v24.0_2025.07.29.pdf (S, a test plan, not the spec)
- S38 The Register and Computer Weekly on the release: https://www.theregister.com/2024/01/17/nvme_specs_get_an_update/ and https://www.computerweekly.com/news/366567258/NVM-Express-boosts-computational-storage-standards (S)
- C: `crates/chunk-store/src/pack_io.rs`, `crates/chunk-store/src/mem.rs`, `crates/chunk-store/src/extsort.rs`, `crates/metadata/src/{mount_lock.rs, store_io.rs}`, `crates/metadata/src/segment/{writer,switch}.rs`, `crates/metadata/src/wal/mod.rs`, `crates/slicefs-cli/src/ctl.rs`, `crates/slicefs-traits/src/key.rs`

---
*Feature research for: storage-backend abstraction, SliceFS v2.5*
*Researched: 2026-12-02*
