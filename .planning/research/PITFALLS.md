# Pitfalls Research

**Domain:** SliceFS v2.5 "Storage backends": one storage abstraction (chosen from 3 measured prototypes) for the local file system, S3 / object stores and the in-memory fault mock, added to an existing crash-safe Rust FUSE dedup store with online GC. Only the local FS backend ships in v2.5; S3 and the mock are what each prototype must run on.
**Researched:** 2026-12-02
**Confidence:** HIGH for items read from the current code (file references are repo-relative). MEDIUM for S3 facts taken from AWS and Cloudflare documentation. LOW where marked. Nothing here was run: no spike or test was executed for this research.

## Scope

**Scope change (owner, 2026-12-02):** NVMe KV is postponed. v2.5 backends are local FS, S3 and the in-memory fault mock. NVMe KV has only a short note at the end (see "Note for later: NVMe KV").

This file covers only what is new in v2.5. It does not repeat the v2.2 to v2.4 material.

There is no ROADMAP for v2.5 yet, so phases are named by topic. Use these names when you build the roadmap:

- **Research**: abstractions in other systems, S3-compatible servers, the exact S3 test server.
- **Criteria and harness**: pre-registered scoring rules, a bench harness that is the same for every prototype, the contract test suite.
- **Prototypes**: three designs, each on local FS, S3 and the mock.
- **Decision (ADR)**: scored comparison, written decision.
- **Chunk-store migration**: `PackIo` and the chunk-store files move onto the chosen abstraction.
- **Log and control migration**: write log, segments, gc-tmp, extsort, mount lock and `ctl/` spool move onto it.
- **Close-out**: coverage, bench parity, docs.

**One ordering rule:** the contract test suite (the durability and GC rules written as tests that run on every backend) comes before the first prototype. A prototype without it measures speed and never correctness.

## What the code already tells us

Read from `crates/chunk-store/src/pack_io.rs` and `crates/chunk-store/src/lib.rs`. These facts drive most pitfalls below.

- `PackIo` has about 22 methods. It is the only seam of the chunk store, and the only strategy besides `FileIo` is `MemIo` (`mem.rs`, with about 30 fault and hold switches such as `fail_next_syncs`, `hold_syncs`, `crash`, `flip`, `set_space_left`).
- The files outside `pack_io.rs` that call `std::fs` directly (counts of matching lines): `slicefs-cli/src/ctl.rs` 81, `mount.rs` 33, `header.rs` 31, `roots.rs` 21, `online_gc.rs` 20, `chunk-store/src/extsort.rs` 21, `metadata/src/segment/switch.rs` 18, `seed.rs` 16, `scrub.rs` 14, `stats.rs` 11, `metadata/src/wal/mod.rs` 9, `rehash/map.rs` 6, `mount_lock.rs`, `segment/writer.rs` and others. The log and control side is larger than the seam, and it has no fault mock at all.
- Four default methods read a whole file into RAM: `read`, the default `read_part`, the default `file_len`, and the default `write_durable_parts` (it collects pieces into a `Vec`). The comment on `map_run` already records one lesson of this kind ("a wrapper that forgot to pass it on would silently put lookups back on `read_at`").
- `exists() -> bool` and `list()` (with `filter_map(|e| e.ok())`) have no error path. On a local disk that is fine. On a network backend "the call failed" would read as "the file is not there".
- `open_read` returns a reader and `map_run` returns a mapping that stay valid after `remove`. GC and merge rely on that (`RunMap` doc: "the file system keeps a removed file while a mapping of it exists").
- A pack is written with `write_at(offset)`, then `sync()` makes every earlier write durable. `punch` frees blocks inside a pack in place and the pack keeps its length. `set_len` exists.
- The GC race is closed by a touched set under the store lock: `put` of an existing object calls `inner.touch(id)` under the lock (`lib.rs` around line 1905), and GC checks the touched set per group and drops the plan of any pack that has a touched object (`lib.rs` around line 2813-2829). Before a punch GC writes the new `.idx` durably, marks the pack header `PACK_PUNCHED`, syncs, and only then punches (`lib.rs` around line 3330). This is an in-process protocol.
- The locks have ranks (`Rank::Head` to `Rank::Store`, `sync.rs`), a debug checker, and measured holds of 262 us (macOS) and 1967 us (Linux). The step wait limits are 10-15 s and end in EIO.

---

## Critical Pitfalls

### Pitfall 1: Whole-file reads hidden in default methods (breaks "no whole file in RAM")

**What goes wrong:**
An S3 or mock backend implements only the required methods. The defaults then give `read_part` by reading the whole object, `file_len` by reading the whole object, and `write_durable_parts` by buffering the whole file. Everything compiles, all tests pass on small stores, and a 4 GiB pack or a 600 MB run file now costs its size in RAM. The same failure appears again when a prototype returns `Vec<u8>` or `Bytes` for each read: a ranged GET of one record then allocates and copies once per call.

**Why it happens:**
Default methods are written as a convenience for the second implementation. The bounded-memory rule is a property of the whole system and no type enforces it.

**How to avoid:**
- No default method that allocates in proportion to a file size. Every backend must write `read_range`, `len` (HEAD), and a streaming durable write. A missing one is a compile error.
- The contract test suite has a memory test: run the large-file cases (a 256 MiB object, a 1 GiB streamed write) with a counting allocator or `VmHWM` budget on every backend, and fail above a fixed bound.
- Read API takes `&mut [u8]` (caller-owned buffer) for the hot path, as `read_at` does today. Return owned buffers only for cold paths (manifest, `.idx` window).
- Write streaming has a part size cap per call (the abstraction states the largest piece it ever holds). For S3 that is the multipart part size: 5 MiB minimum for all but the last part, 10,000 parts maximum per upload (S3 documentation; MEDIUM). A pack larger than part size times 10,000 cannot be one object, so pack size and part size must be chosen together.

**Warning signs:**
A trait method with a default body. A `Vec<u8>` in a trait return type on the read path. A bench whose RSS grows with file size.

**Phase to address:** Criteria and harness (memory test and the "no default" rule), Prototypes (each must pass it).
**Confidence:** HIGH (code read).

---

### Pitfall 2: "Removed file stays readable" is a local FS property, not a storage property

**What goes wrong:**
`RunMap`, `open_read` and `open_run` give readers a handle that survives a `remove`. GC, merge and compaction remove files while readers (index lookups, FUSE reads) still hold them. On S3 a DELETE makes every later ranged GET return 404. A reader that opened a pack before GC removed it fails mid-read with an error that the store reads as damage or "object missing", and then may request an index rebuild (the code does this for `Error::Corrupt`).

**Why it happens:**
The seam was shaped on a POSIX file where unlink and open are decoupled. The trait documents it only in a comment on `RunMap`.

**How to avoid:**
- Write the rule as an explicit contract line: "a removed object is still readable by every handle opened before the removal, until the handle is dropped". Local FS gets it free. For S3 the backend must provide it: delay the DELETE until the last handle drops (reference count in the backend object, plus a grace period for other processes), or move removal into a separate "retire then purge" step.
- A contract test: open a reader, remove the file, read through the reader, drop, and only then see "not found".
- Distinguish error kinds in the trait: `NotFound` (definite), `Transient` (retry), `Unsupported`. Never fold network errors into `Corrupt` or `NotFound`.
- Rule out the mmap path for object stores explicitly: `map_run` returns `None`, and the cost is measured, not guessed (see Pitfall 8).

**Warning signs:**
GC tests that pass on `MemIo` only because `MemIo` keeps a clone of the `Arc` data. A reader error of kind NotFound during a bench with GC on.

**Phase to address:** Criteria and harness (contract test), Prototypes.
**Confidence:** HIGH (code read) for the local side; MEDIUM for the S3 behaviour (a deleted object is gone; no "open handle" state).

---

### Pitfall 3: Publishing a root that points to data that is not yet durable

**What goes wrong:**
On local FS the order is: pack records `write_at`, `sync`, `sync_dir`, then the `RootUpdate` in the write log is made durable (the checkpoint table in `docs/design/chunk-store.md` shows "Sync: the packs and the index of the new objects are durable" before the new root). A backend that acknowledges a write before it is durable (an async S3 client, a write-behind cache, a KV flush that returns early) lets the root be published first. After a crash the root names a chunk that does not exist. The crash tests catch this only if the fault model can lose acknowledged-but-unsynced data on that backend.

**Why it happens:**
"sync" has three meanings. Local: `fsync` or `F_FULLFSYNC` (a plain `fsync` on macOS does not flush the drive cache, see `full_sync`). S3: a PUT that returned 200 is durable (strong, replicated). Mock: whatever the mock models. A single `sync()` method hides that on S3 the durable point is the completion of the PUT or `CompleteMultipartUpload`, not a call after it, and that an unfinished multipart upload has no readable object at all.

**How to avoid:**
- The abstraction names the durable point per operation, not a generic `sync`: `put_object` returns when durable; `append`-like handles say what `sync` covers. Write the ordering rule in the contract: "no root or manifest write may start before the `await` of every object it references".
- `MemIo` must keep a model of "acknowledged but not durable" for each backend flavour (it has `crash()` and `hold_syncs`; check that `crash()` drops unsynced writes for the S3-shaped mock too, and that a PUT in flight at crash time is either wholly absent or wholly present, never partial).
- Crash tests run on the mock configured as each backend's semantics. This is the only way to test S3 ordering in CI without a network.
- Keep the local FS ordering exactly as is during migration. A reorder "for cleanliness" is a data-loss bug that unit tests do not see.

**Warning signs:**
A prototype where `sync` is a no-op for the S3 backend. A crash test that only kills the process and never drops cached writes (a process kill does not lose page cache; a power loss does, and the project has `FileIo::unsynced` for tests, which turns sync off).

**Phase to address:** Criteria and harness (ordering contract and crash-model flavours), Chunk-store migration (verify with the existing crash tests).
**Confidence:** HIGH for local (code read), MEDIUM for S3 (AWS strong consistency announced December 2020: all GET, PUT and LIST are strongly consistent).

---

### Pitfall 4: Atomic replace and directory sync do not exist on S3, and the tests that cover them do not move

**What goes wrong:**
`write_durable` is temp file, `fsync`, `rename`, `sync_dir`. S3 has no rename (a "rename" is copy plus delete) and no directory. A PUT of one object is atomic, so a small replace is easy, but three things break:
1. `MANIFEST` (the list of live index runs) and `TRUST` are replaced in place. Two writers (two mounts of one store, #92, later) can overwrite each other: last writer wins silently.
2. `sync_dir` has no meaning. If the abstraction keeps it, the S3 backend implements it as a no-op, and the code that relied on "creation is durable after `sync_dir`" is correct only by luck.
3. Listing is the only way to find files that were created but never named by a manifest (the open scan removes "pending runs" if no MANIFEST lists them). A LIST over a prefix with millions of objects is paged (1,000 keys per page on S3; MEDIUM) and costs a request per page.

**Why it happens:**
The abstraction is drawn from the POSIX calls the code makes today.

**How to avoid:**
- Make "replace a small control object atomically and durably" one operation (`put_replace`) and "create if absent" another (`put_if_absent`). Do not expose `rename` and `sync_dir`. Local FS implements them with temp, rename and `sync_dir` inside the backend. S3 uses a single PUT.
- For anything with more than one writer, use compare-and-swap on the object version (If-Match on ETag) and a loop; for create-once use `If-None-Match: *`. Support differs by server, see "Integration Gotchas" and test with a startup capability probe, as `FileIo::can_punch` does for punching.
- Keep every list bounded: store a manifest of numbers instead of listing a prefix wherever the format allows. Where a list is needed (orphan cleanup), run it in pages and never collect all names (the current `list()` returns a `Vec<u64>`).
- Do not change the on-disk format of v2.5 for this: the owner's no-compat rule allows it, but format changes in the same milestone as the migration make a failure impossible to bisect. Change the format only if the ADR says it is needed.

**Warning signs:**
A trait with `rename` in it. `sync_dir` still on the trait after the ADR. A manifest replace without a version check on S3.

**Phase to address:** Prototypes (each must show `put_replace` and `put_if_absent` on S3), Decision (score "crash semantics"), Log and control migration.
**Confidence:** MEDIUM (AWS documents If-None-Match and If-Match on PutObject, CopyObject and CompleteMultipartUpload; If-None-Match accepts only `*` on AWS).

---

### Pitfall 5: Online GC protocol assumes one process, a local lock and in-place punch

**What goes wrong:**
Today GC and `put` meet under one store lock in one process. `put` that finds an existing object calls `touch(id)`, then GC at the end of each group drops the plan for every pack that holds a touched object (`gc_group`). Before a punch it writes a new `.idx` and sets `PACK_PUNCHED` in the header, then punches in place. On an object store:
- There is no punch. A dead record in a pack cannot be freed. The only way to get space back is to rewrite the pack (read live records, PUT a new object, DELETE the old one). Write amplification is the live fraction rewritten per pass, and a pack at 90% live costs a full rewrite to free 10%.
- A dedup hit and a delete race across a network. A writer deduplicates to object X in pack P and the GC deletes P between the lookup and the root publish. Locally the touched set under the store lock closes this. With two processes (a second mount, a repair tool, the future decentralized case) the touched set is not shared, so GC deletes P and the writer's root references a missing chunk. Even in one process, the touched set only works if the delete is ordered after the "plan dropped" check; with a slow DELETE and a retried request, that order can invert.
- DELETE of an object that readers still use (Pitfall 2) and a delete that succeeded on the server but timed out at the client (retry gets 404, GC reads it as "already gone", which is fine, but a retried PUT of the replacement may reorder).
- Costs: DELETE on S3 is a request per object (batch delete up to 1,000 keys per call, MEDIUM). Some classes bill early deletion. GC pacing (`GcPacer`) was tuned for disk I/O, not request rate.

**Why it happens:**
The in-place punch and the local lock make GC cheap and safe locally, so the protocol never needed a durable "do not delete" marker.

**How to avoid:**
- Design the GC step of each prototype as: write new pack, publish the new index state (one atomic replace), then retire the old pack with a delay. Never delete in the same step that publishes.
- Add a grace period (a "tombstone then purge" step with a time bound longer than the longest reader hold and the longest write-to-root-publish time). State the bound in the ADR and test it with `MemIo` hold switches (`hold_syncs`, `hold_creates`) set to park a writer between "dedup hit" and "root published".
- Single-writer lease for the whole store in v2.5 (the mount lock exists). Say plainly in the ADR that S3 multi-process GC is out of scope and not safe.
- Keep local FS `can_punch` behaviour exactly. An abstraction with `can_punch() == false` already works (GC "keeps dead records in the index so that compaction still counts their bytes"). Extend that path, do not replace it.
- Measure write amplification of compaction on S3 with a pre-registered number (bytes PUT per byte freed), not just wall time.
- Lifecycle and multipart garbage: an abandoned multipart upload costs storage until aborted. Set a lifecycle rule `AbortIncompleteMultipartUpload` (AWS recommends it) and have the backend abort uploads it started when a write fails. A crash leaves uploads behind, so a startup "list multipart uploads" sweep is needed (MEDIUM).

**Warning signs:**
A GC prototype that deletes inside the same call that publishes. No test that parks a writer between dedup hit and root publish. A write amplification number missing from the bench report.

**Phase to address:** Prototypes (GC on S3 flavour), Decision (GC cost is a scored criterion), Chunk-store migration (local FS keeps punch).
**Confidence:** HIGH (code read of `put`, `gc_group`, punch order), MEDIUM (S3 rules, lifecycle), LOW for exact request-rate limits (not verified).

---

### Pitfall 6: Network I/O under ranked locks, and a hot path that crosses the seam in microseconds

**What goes wrong:**
The six lock sites hold at most 262 us (macOS) and 1967 us (Linux). The step wait limit is 10-15 s and then gives EIO. A remote backend with 10-100 ms per request, called while a `Rank::Store`, `Cell` or `Gate` lock is held, turns every holder into a convoy and trips the wait limits. The debug rank checker does not see it: ranks are about order, not about how long a lock is held across a blocking call. The commit gate is especially exposed because a commit waits for the longest hold.

**Why it happens:**
The abstraction is written to be sync (as today) so that it fits the existing code. A sync call to S3 looks the same as a call to a disk at the call site.

**How to avoid:**
- Decide in the ADR if the trait is sync or async. A sync trait with a blocking S3 client is acceptable for v2.5 only if the prototype shows that no lock above `Rank::Store` is held across a remote call, and the existing `SyncWait`/`write_wait` pattern (wait without the lock first, LOCK-01) is applied to remote writes.
- Add a debug assertion to the lock shim: a lock held longer than a fixed bound across a backend call logs and fails in tests (the shim already has `lock_stats.rs`).
- Never mix a runtime into the lock-ranked code. If the S3 client needs `tokio`, keep it behind a thread that owns the runtime and give the store a plain blocking handle, and measure the added thread hop in the local FS path (it must be zero: local FS must not go through the hop).
- Keep the write log local (see Pitfall 7).

**Warning signs:**
A `block_on` inside a method that is called under `inner.lock()`. A prototype whose local FS bench is slower only because it was written as async.

**Phase to address:** Criteria and harness (hold-time budget), Prototypes, Chunk-store migration (lock-rank and loom/TSan gates must still pass).
**Confidence:** HIGH (code read of ranks and holds), MEDIUM (design judgement).

---

### Pitfall 7: The write log and the ctl spool on remote storage

**What goes wrong:**
The write log syncs on every acknowledged durable operation (`wal/mod.rs`, `flush_on_fsync.rs`, `per_op.rs`; write-behind with a bounded unsynced amount, #170). S3 has no append and no `fsync`; each durable record is a PUT with 10-100 ms latency and a request fee. Small objects cost per request, not per byte: a log of tiny records becomes the dominant bill and the dominant latency. Putting `ctl/` (a request spool with polling) on S3 turns each poll into a LIST. S3 Express One Zone supports append, but only for directory buckets of that storage class, with at most 10,000 parts per object and 5 GB per append request (AWS documentation; MEDIUM), so it is not a general answer.

**Why it happens:**
The task text says every prototype covers the root log, write log and temp and control files. "Covers" gets read as "must run remotely".

**How to avoid:**
- State in the criteria: the write log, the `ctl/` spool, `mount.lock`, gc-tmp and extsort are local-only by contract. The abstraction has a second, narrower role for them ("local scratch and log"), and prototypes show only that this role is implemented by local FS and the mock. A remote log is a design for a later milestone. Score "can this role be remote later" as a note, not a gate.
- The root pointer (the `RootUpdate` checkpoint) on S3 is a different matter: it must be one atomic replace with version check (Pitfall 4). A remote store with a local log means the log and the root can disagree after a lost local disk. Document that the local log is the commit point and the remote root is a published copy, or reject S3 as a primary store in v2.5 and say it is "pack storage only".
- If a remote log is tried, batch records into one PUT per group-commit interval and measure latency per acknowledged `fsync`, not throughput.
- `mount.lock` as an S3 object is a lock with no owner liveness; use the local lock plus an optional remote lease with expiry later.

**Warning signs:**
A prototype that uses `PackFile` (positional write plus sync) for the log on S3. A bench that reports MB/s for the log.

**Phase to address:** Research (decide the roles), Criteria and harness, Log and control migration.
**Confidence:** MEDIUM.

---

### Pitfall 8: Designing for the lowest common denominator, or for the richest backend

**What goes wrong:**
Two opposite failures. (a) The trait is drawn so that S3 can implement it: whole-object `put`/`get` and ranged reads only. The local FS then loses `write_at` into the active pack, `sync_handle` (a second descriptor that syncs while writes continue), `writer()` (positional writes from many threads without `&mut`), mmap of run files with `MADV_RANDOM` (the 17-05 spike: 7.6 times less data read and 1.7 times faster per hit at 585 MB), and punch. The index lookup path loses the mapping and every lookup does a `read_at` syscall plus a copy. (b) The trait is drawn as the local FS (positional writes, set_len, punch, mmap) and S3 cannot emulate it, so the S3 backend is a pretend one, with a local cache file doing the real work.

**Why it happens:**
Each prototype author starts from the backend they know. The criteria ("backend fit" and "bench loss") pull in different directions.

**How to avoid:**
- Split the trait by capability, not by backend: a small required core (create, ranged read, whole-object durable put, remove, list) and optional capabilities that a backend reports (`positional_write`, `map`, `punch`, `append`, `atomic_replace`, `conditional_put`). Callers ask for a capability and fall back. `can_punch()` and `map_run() -> Option<RunMap>` already work like this; extend the pattern and keep them as is.
- Write down which operations the hot paths use today (pack append, pack ranged read, run mmap read, `.idx` window read, durable replace) and measure each on local FS before the migration. These are the "no bench loss" baselines.
- Require each prototype to show the S3 backend running the same code paths as the local FS through the capability fallbacks, with no S3-only code in the store.
- Do not call `Box<dyn PackFile>` per read: look at the per-read call count in the existing benches before and after (see Pitfall 10).

**Warning signs:**
A prototype whose local FS backend has no `map`. A prototype where S3 "supports" `write_at` by buffering a whole pack. A `cfg(feature = "s3")` branch inside chunk-store logic.

**Phase to address:** Criteria and harness (capability list and baselines), Prototypes, Decision.
**Confidence:** HIGH (code read and the recorded mmap spike numbers).

---

### Pitfall 9: Prototype comparison bias (unequal effort, one metric, sunk cost, criteria after data)

**What goes wrong:**
Three prototypes are built in sequence. The first gets the most effort and the most tests; the third is rushed and loses. Or the scoring weights are written after the numbers are known and the favourite wins. Or one metric (throughput on local FS) decides. Or someone who built a prototype for two weeks defends it.

**Why it happens:**
Normal for any design bake-off. The project already solved this once: v2.3 Phase 25 pre-registered the bench rules and decided layout "a" by rule, even though the owner could revisit the tolerance.

**How to avoid:**
- Pre-register before any prototype code: the criteria, weights, pass/fail gates, the workloads, the number of runs, the noise rule, the tie-break rule, and what "no bench loss" means in numbers (for example, each local FS bench within 2% median and 5% p99 of the baseline, with a stated confidence rule). Commit this as a document and do not edit it after the first measurement; changes go in a dated amendment with a reason.
- Separate hard gates from scores: gates (no whole file in RAM, ordering contract, GC safe, memory bound, contract tests pass on all three backends, coverage) are pass/fail. Scores (code impact, backend fit, bench) decide among survivors. A prototype that fails a gate is out, however fast.
- Equal effort: a fixed time box per prototype, the same contract test suite, the same bench harness, and the same backends. Record lines of code and days for each so that "effort" is a visible number.
- The harness is written first and independently, and runs every prototype through the same binary with a backend flag.
- Have the third reviewer (or the advisor role) read each prototype against the criteria, not the author.
- Plan for the ADR to choose "none of the three" or "a mix" only through a written rule, not by feel.

**Warning signs:**
Weights in a commit that is newer than the first bench result. Prototype test counts that differ by a factor of two. A prototype with no S3 run.

**Phase to address:** Criteria and harness (before Prototypes), Decision.
**Confidence:** HIGH (the project's own practice in v2.3 Phase 25).

---

### Pitfall 10: Benchmark noise: warm cache, Docker and OrbStack variance, loaded host

**What goes wrong:**
- The page cache is warm, so local FS "reads" are RAM reads, and a mmap prototype looks free. The existing 17-05 spike showed the effect flips with cold cache and size (readahead helped at 58 MB, hurt at 585 MB).
- OrbStack and Docker on macOS add a VM and a virtual file system. The project has already seen loaded-host noise. A bench that ran while a build or test ran in another container is not a measurement. A shared Docker target volume and sccache add I/O load.
- `FileIo::unsynced` turns off all sync. A backend compared with it on one side and a synced backend on the other is a comparison of fsync, not of designs.
- S3 tests against a local server (MinIO or a mock) over the Docker network measure the server on one host, not S3: latency is about 1 ms, not 20-100 ms. Throughput numbers of the S3 backend say nothing about real S3.
- `F_FULLFSYNC` on macOS and `fsync` on Linux differ by a large factor; a result from one host does not transfer.
- A huge `target/` directory makes every test binary start slow (the project saw 840k files give 16 s), which spoils any wall-clock number that includes startup.

**Why it happens:**
Benchmarks are run where they are convenient. The project has the gate that Linux FUSE tests run in OrbStack and macOS mounts run only on CI or by hand.

**How to avoid:**
- Pre-register the environment: one named host (or the Linux CI runner), idle (record `uptime` load before and after), same sync mode on every side, cold-cache runs (drop caches on Linux, `purge` on macOS) next to warm runs, at least N runs with median and spread, and discard runs where the load average passed a bound.
- Report two kinds of numbers: bytes read and syscall counts (stable, `MemIo` already counts `reads` and `bytes_read`) and wall time (noisy). Decide by the stable ones first.
- For S3, inject a fixed latency (for example 20 ms and 80 ms) into the test server or a proxy, and report per-request counts and bytes, since cost is per request. Say in the report that numbers are shape, not S3 truth.
- Run each bench with `cargo clean` first if the target dir is large, or time only inside the process.
- Do not decide on one metric: the scored table has bench, backend fit, crash semantics and code impact as the task lists, and the gates in Pitfall 9.

**Warning signs:**
A bench spread above the claimed difference. A claimed gain below 5% from one run. The same bench giving different winners on macOS and Linux.

**Phase to address:** Criteria and harness (environment rules), Prototypes (run), Decision.
**Confidence:** HIGH (project history: loaded-host noise, huge-target slowdown; mmap spike numbers in `pack_io.rs`).

---

### Pitfall 11: Big-bang migration of chunk-store and the log side

**What goes wrong:**
All of `chunk-store` (about 16,000 lines) and the code that calls `std::fs` directly in `slicefs-cli` and `metadata` are changed in one branch. The workspace has about 2,300 tests. One failure cannot be traced to its cause, coverage drops under the 95% floor, the crash tests (which are slow and run in Docker) are rerun for each fix, and merging gets blocked behind a long-lived branch with conflicts.

**Why it happens:**
A new trait feels like a single change. The two worlds (chunk-store through `PackIo`, everything else through `std::fs`) have different test coverage: the first has `MemIo`, the second has none.

**How to avoid:**
- Strangler order, each step its own PR with the full suite green and the bench baseline checked:
  1. Introduce the new trait; implement it for `FileIo` as an adapter that calls today's code. No behaviour change. The old `PackIo` stays as the implementation.
  2. Move chunk-store call sites over, one `Kind` at a time (Pack, then Idx, then Run and Manifest, then Trust).
  3. Port `MemIo` to the new trait, keeping every fault switch, before removing the old trait.
  4. Only then move the log and control files, one component per PR: extsort, gc-tmp, segments, write log, mount lock, `ctl/`.
  5. Delete the old seam last.
- Before step 4, add a fault-injecting mock for the log side (it has none today) so that crash behaviour is tested in-process, not only in Docker.
- Treat `cas-local` (`disk_block_store.rs`, 8 `std::fs` lines) as dead v1 code: delete it first or exclude it from the scope, so it does not become a fourth thing to migrate.
- Keep the 95% coverage floor per PR, not at the end. A new trait with an adapter and a forwarding layer lowers coverage by adding lines that only a backend test hits: write the contract test suite so that it runs against `FileIo`, `MemIo` and the S3 test backend, and count it in coverage.
- Run the safety gates (clippy, Miri on the unsafe parts such as `RunMap`, TSan, loom, deadlock stress, Kani) in the release gate as the v2.2 rule says, and run them once on the migration branch before the last PR, not only on release day.

**Warning signs:**
A PR over a few thousand changed lines. `MemIo` still on the old trait while production code is on the new one. A crash test skipped "for now".

**Phase to address:** Chunk-store migration and Log and control migration (the step order is the roadmap), Close-out.
**Confidence:** HIGH (code facts; the strangler approach is standard practice).

---

### Pitfall 12: Losing the fault mock's value (MemIo) and the lock-rank checks during the move

**What goes wrong:**
`MemIo` has about 30 switches and the tests depend on them (`fail_next_write_durable`, `hold_pack_writes`, `crash`, `flip`, `set_space_left`, `open_handles`, `peak_handles`). A new abstraction with a simpler mock drops switches silently and tests that "pass" no longer test the fault. A test that lost its fault injection still goes green. Similarly the rank checker (`Rank`, `rank::enter`, `track` in debug builds) only sees locks made through the `sync` shim: a new backend that uses `std::sync::Mutex` directly or a runtime's own locks escapes it. Loom models (`cfg(loom)`) of the commit gate and others do not model the new code.

**Why it happens:**
The mock is test code and nobody owns it. A rewrite copies the happy path.

**How to avoid:**
- Count the uses of each `MemIo` switch in tests (grep) before the migration and keep a table; each switch must have an equal or stronger equivalent, and a "mutation" check: remove the fault in the new mock and see the test fail.
- Make the mock configurable as a backend flavour (local-like, S3-like with per-request latency, loss of unsynced data on `crash()`), as in Pitfall 3, so that the same fault tests run on all flavours.
- Backend code takes locks from the `sync` shim with a rank. Add a rank for backend internals if needed (below `Rank::Store`) and run the debug checker and TSan on the new code.
- Do not let a backend client library own long locks that the checker cannot see; wrap or isolate it behind its own thread (Pitfall 6).

**Warning signs:**
A drop in the number of `MemIo`-based tests. Coverage falling in `mem.rs` only. A fault test that no longer fails when the fault is removed.

**Phase to address:** Criteria and harness (mock flavours and switch inventory), Chunk-store migration.
**Confidence:** HIGH (code read of `mem.rs`, `sync.rs`).

---

## Moderate Pitfalls

### Pitfall 13: Error model: "not found", "failed" and "unknown outcome" collapsed into `io::Error`

**What goes wrong:**
`exists() -> bool` and `list()` swallow errors. On S3 a timeout after a PUT may have succeeded. `create` says "it must not exist": a retry after an unknown outcome fails with "exists", and a retry of a remove gets 404. A client library retries for you (and sends a second PUT), so the retry layer and the store's own `retry.rs` stack and multiply wait times or hide errors.
**Prevention:** One error enum (`NotFound`, `AlreadyExists`, `Transient`, `Unsupported`, `Corrupt`, `UnknownOutcome`). `exists` and `list` return `Result`. Make writes idempotent by name (objects are content-named or numbered by the store, so a repeated PUT of the same bytes is safe) and say so in the contract. Pick one retry layer.
**Phase:** Criteria and harness (error contract), Prototypes.

### Pitfall 14: Conditional-write support differs between S3-compatible servers

**What goes wrong:** Code relies on `If-None-Match: *` and `If-Match` and runs on one server only.
- AWS S3 supports both on PutObject, CopyObject and CompleteMultipartUpload; `If-None-Match` accepts only `*`; concurrent requests may give 409 and a racing delete gives 409 or 404; requests must be Signature V4 signed.
- Cloudflare R2 accepts both headers on PutObject and multipart, evaluated atomically; `If-Match` uses strong comparison and `If-None-Match` weak comparison (R2 documentation).
- MinIO: its blog says it added conditional write in 2023 and supports both; its current compatibility page lists only `If-Match` in the conditional table. LOW confidence; test the exact version used.
- Google Cloud Storage: its own API uses `x-goog-if-generation-match` (XML) or `ifGenerationMatch` (JSON); documentation on `If-None-Match` on writes through the S3 interop layer was not found; preconditions on multipart uploads in the XML API are reported as not implemented. LOW confidence.
- OVHcloud documents both for PutObject, DeleteObject and CompleteMultipartUpload.
**Prevention:** A capability probe at open (try a conditional create of a probe object, as `can_punch` does) and a fallback: if no compare-and-swap, the backend refuses a multi-writer role and runs as single writer only. Pick one S3 test server for CI (MinIO or a local mock) and say that real S3 and R2 are checked by hand or by a gated test. Do not use a Rust client's "conditional put" abstraction without reading how it maps to each server (the `object_store` crate keeps separate precondition code per provider, MEDIUM).
**Phase:** Research (matrix), Prototypes (probe).

### Pitfall 15: S3 consistency history leaks into the design

**What goes wrong:** Older designs (and S3-compatible servers and some caches) assume eventual list consistency and use a side manifest or retries. AWS made GET, PUT and LIST strongly consistent in December 2020 (AWS announcement), so the abstraction need not assume the weak model on AWS. But other S3-compatible stores may differ, and a design with a "list after write" pattern can fail on them.
**Prevention:** Do not depend on LIST to find what you just wrote; the manifest names live objects. State in the ADR which consistency is assumed (read-after-write for a single key, no cross-key order), and test the S3 mock with a delayed-visibility flavour.
**Phase:** Prototypes, Decision.

### Pitfall 16: Prototype S3 backend uses the wrong test target

**What goes wrong:** The S3 backend is tested only against an in-process fake that implements the happy path (no 409, no 412, no 503 slow down, no partial multipart). Bugs appear at first contact with a real server.
**Prevention:** Two targets: the fault mock configured as S3 (for fault tests) and one real server in a container (MinIO or similar, started by the Docker test setup the project already has). Both run the contract suite. A real AWS run is manual and recorded once for the ADR.
**Phase:** Criteria and harness.

### Pitfall 17: Object naming and listing scale (hot prefixes, million-object listing)

**What goes wrong:** Names like `0000000000000001.pack` in one prefix concentrate load, and an `open` that lists all packs and runs (`list()` returns every number) does O(objects) requests.
**Prevention:** Open reads the manifest, not a list. List only for recovery. Put packs under a hashed or numbered prefix if the S3 limits matter (per-prefix request rates; exact numbers not verified here, LOW). Do not invent sharding in v2.5 unless a measured need appears (owner rule: no work before it is needed).
**Phase:** Prototypes, Decision.

### Pitfall 18: Integrity is only as good as what the backend checks

**What goes wrong:** S3 ETag is not always a content hash (multipart ETags are not an MD5 of the data). A backend that trusts the ETag for verification misses damage. Local scrub reads with `read_at` where errors are values; a remote read returns bytes that may be truncated by a proxy.
**Prevention:** SliceFS verifies the BLAKE3-256 object ID on read (`get_verified`) and uses the CRC of records; keep that, and send a checksum header (`x-amz-checksum-*`) on PUT where the server supports it. Never use ETag as a content hash.
**Phase:** Prototypes.

### Pitfall 19: Crash and soak tests only run on local FS

**What goes wrong:** The migration passes local crash tests (Docker, ref actor, kill during commands) but nothing tests the S3 backend under crash. The decision then rests on theory.
**Prevention:** For each prototype, run the in-process crash tests on the S3-flavoured mock (drop of unacknowledged PUTs, a PUT that is in flight at crash, a lost DELETE response) and run one short Docker crash run on the S3 server. Mark which crash checks are not done for each backend in the ADR.
**Phase:** Prototypes, Decision.

---

## Minor Pitfalls

### Pitfall 20: Naming and docs drift
The trait name stays `PackIo` after it covers non-pack files, or `store-format.md` and `chunk-store.md` still describe `std::fs` steps. **Prevention:** rename at the last migration PR; update `docs/design/chunk-store.md` (checkpoint table) in the same PR as the ordering rule.
**Phase:** Close-out.

### Pitfall 21: Dependency weight
An S3 client (AWS SDK, `object_store`, `rusty-s3`) adds a large tree, a runtime and a licence review (the owner rule: no licence text in public issues; check licences privately). A feature flag keeps it out of the default build, but a flag doubles the CI matrix and hides compile errors.
**Prevention:** One feature, built in CI on Linux; compare compile time and binary size in the ADR.
**Phase:** Research, Decision.

### Pitfall 22: macOS and Linux differences kept in the backend, not in the callers
`F_FULLFSYNC`, `F_PUNCHHOLE`, `fallocate` stay inside the local backend (already true). A new generic layer must not add `cfg(target_os)` branches.
**Prevention:** review checklist item.
**Phase:** Chunk-store migration.

---

## Technical Debt Patterns

| Shortcut | Immediate Benefit | Long-term Cost | When Acceptable |
|----------|-------------------|----------------|-----------------|
| Trait default methods that read the whole file | Second backend compiles fast | Silent break of "no whole file in RAM" | Never |
| `sync_dir` and `rename` kept on the trait | Local code does not change | Every non-POSIX backend fakes them | Only inside the local backend, not on the public trait |
| S3 backend with a local cache file that does the real work | Prototype runs sooner | Not a real S3 result; hides write amplification | Never in the comparison; fine as a labelled experiment |
| One shared fault mock with fewer switches | Smaller migration | Tests go green without testing faults | Never; port every switch |
| Delete-on-publish GC for S3 | Simple code | Lost data when a writer deduped to the deleted pack | Never; use retire then purge with a grace bound |
| Remote write log in v2.5 | "Complete" abstraction | Per-record latency and cost; wrong commit point | Only as a measured, non-gating experiment |
| `async` trait with `block_on` in the lock paths | Reuse of an S3 client | Network waits under ranked locks, EIO at 10-15 s waits | Never under `Rank::Store` or above |
| Criteria edited after first bench | Chosen design matches the preferred one | Decision not trusted; owner must redo it | Never; use a dated amendment |

## Integration Gotchas

| Integration | Common Mistake | Correct Approach |
|-------------|----------------|------------------|
| AWS S3 | `If-None-Match` with a value other than `*`; unsigned (SigV2) requests with conditional headers | `If-None-Match: *` only; SigV4; handle 409 and 412 as defined outcomes |
| AWS S3 multipart | Parts under 5 MiB (except the last), more than 10,000 parts, never aborting failed uploads | Part size from pack size; abort on failure; lifecycle `AbortIncompleteMultipartUpload`; startup sweep |
| AWS S3 Express One Zone append | Treating append as a general log primitive | Only directory buckets of that class; 10,000 parts and 5 GB per append; not portable |
| Cloudflare R2 | Weak ETags with `If-Match` never match | Use strong ETags from the server response |
| MinIO | Assuming `If-None-Match` works because AWS does | Probe at open; pin the tested server version |
| GCS | Assuming S3-style conditional headers through the interop layer | Probe; plan for `x-goog-if-generation-match` in a native backend later |
| Client library retries | Library retries plus the store's `retry.rs` | One retry layer; idempotent names |
| Local FS (kept) | New layer adds a copy per read | Keep `read_at(&mut [u8])` and `map_run` on the hot path |

## Performance Traps

| Trap | Symptoms | Prevention | When It Breaks |
|------|----------|------------|----------------|
| One request per record on S3 | Latency per FUSE read in tens of ms, request bill | Read whole records in ranged GETs of at least a pack-window size, cache hot ranges; measure requests per FUSE op | First S3 read bench |
| `list()` of all packs and runs at open | Open time grows with object count | Open from manifest | Above about 10^5 objects |
| Compaction rewrite on S3 | Bytes PUT per byte freed far above 1 | Pre-registered write-amplification bound; compaction threshold by live fraction | Packs at 70-90% live |
| `Vec<u8>` return per read | Allocator time, RSS growth | Caller buffer API on the hot path | Many small reads (4/8/32 KiB chunks) |
| `dyn` call per read on the hot path | A few ns each, only matters if the call count is huge | Measure with the existing read benches before accepting a cost; keep one `Arc<dyn PackRead>` per open pack as today | Check, do not assume: it is probably small against a syscall |
| mmap lost for run files | Index lookup does a syscall and copy per probe | Capability `map` stays; fallback only on backends that lack it | Large runs (`MADV_RANDOM_MIN` 256 MiB and up) |
| Warm-cache bench | Local FS looks as fast as RAM | Cold-cache runs in the pre-registered rules | Every local bench |
| Thread hop for async runtime on local path | Extra latency in local FS bench | Local backend never uses the runtime | Any local bench |

## Security Mistakes

| Mistake | Risk | Prevention |
|---------|------|------------|
| Credentials in store config or logs | Leaked keys | Read from the environment or the SDK chain; never write to the store header or `tracing` output |
| Trusting server-side checks instead of the object ID | A damaged or swapped object is accepted | Verify BLAKE3-256 on read (existing) |
| Public bucket or no encryption setting | Data exposure | Out of scope for v2.5; note in the ADR that encryption at rest is a later item |

## UX Pitfalls

| Pitfall | User Impact | Better Approach |
|---------|-------------|-----------------|
| A backend failure shows as plain EIO with no cause | User cannot tell network from disk damage | Keep the error kinds and log the kind once per mount |
| New config switch needed to keep today's behaviour | Existing local stores need new flags | Default is the local backend with no change in CLI or store layout |

## "Looks Done But Isn't" Checklist

- [ ] **Backend trait:** Often missing a memory bound on large files. Verify the 1 GiB streamed write and the 256 MiB read run under the `VmHWM` budget on every backend.
- [ ] **S3 backend:** Often missing multipart abort and the startup sweep. Verify a killed upload leaves nothing after the next open.
- [ ] **GC on S3:** Often missing a test that parks a writer between dedup hit and root publish. Verify with `MemIo` hold switches, and that the grace bound is in the ADR.
- [ ] **Ordering:** Often missing a crash test that drops acknowledged-but-unsynced data. Verify on the S3-flavoured mock.
- [ ] **Mock port:** Often missing switches. Verify the inventory table: every old switch has a test that fails when the fault is removed.
- [ ] **Local migration:** Often missing the log side (it uses `std::fs` directly). Verify a grep for `std::fs` in `chunk-store`, `metadata` and `slicefs-cli` shows only the local backend and test code.
- [ ] **Bench parity:** Often compared warm and on one run. Verify cold and warm medians, same sync mode, and the load average on file.
- [ ] **Coverage:** Often dips from forwarding code. Verify the workspace is at or above 95.00% on each migration PR.
- [ ] **Docs:** Often stale. Verify `docs/design/chunk-store.md` and `store-format.md` name the new durable points.

## Recovery Strategies

| Pitfall | Recovery Cost | Recovery Steps |
|---------|---------------|----------------|
| Criteria changed after data | MEDIUM | Revert to the pre-registered text, re-score, record the amendment |
| Whole-file read found late | MEDIUM | Remove the default, add the memory test, fix each backend |
| Ordering bug (root before data) | HIGH | Stop the migration; restore the old order; add the crash test that would have caught it; check store with scrub |
| GC deleted a pack a writer needed | HIGH | Scrub names damaged files; restore from the refs that still hold the data; add the park test |
| Big-bang branch fails | HIGH | Cut the branch into the strangler steps; land the adapter first |
| `MemIo` switch lost | LOW | Restore from the inventory table; add the "fault removed, test fails" check |
| Bench noise decided the winner | MEDIUM | Rerun on an idle host with the registered rules; amend the ADR |

## Pitfall-to-Phase Mapping

| Pitfall | Prevention Phase | Verification |
|---------|------------------|--------------|
| 1 Whole-file reads in defaults | Criteria and harness; Prototypes | Memory test on every backend |
| 2 Removed file stays readable | Criteria and harness | Contract test: read after remove through an open handle |
| 3 Root before durable data | Criteria and harness; Chunk-store migration | Crash tests on S3-flavoured mock; existing crash tests still green |
| 4 Atomic replace and dir sync | Prototypes; Log and control migration | `put_replace` and `put_if_absent` shown on S3 |
| 5 GC and dedup race, no punch | Prototypes; Decision | Park test; write-amplification number in the report |
| 6 Network I/O under locks | Criteria and harness; Chunk-store migration | Hold-time budget; rank checker, loom and TSan green |
| 7 Write log remote | Research; Criteria and harness | Roles table in the ADR |
| 8 Lowest or richest denominator | Criteria and harness; Decision | Capability list; local baselines held |
| 9 Comparison bias | Criteria and harness (before Prototypes) | Pre-registration commit older than first result |
| 10 Bench noise | Criteria and harness; Prototypes | Environment record in each report |
| 11 Big-bang rewrite | Chunk-store migration; Log and control migration | One PR per step, full suite green each |
| 12 Mock and rank checker lost | Criteria and harness; Chunk-store migration | Switch inventory table; mutation check |
| 13 Error model | Criteria and harness | Error enum; `exists` and `list` return `Result` |
| 14 Conditional write support | Research; Prototypes | Probe at open; server matrix in the ADR |
| 15-19 Consistency, test target, naming scale, integrity, crash on S3 | Prototypes; Decision | Items in the checklist above |
| 20-22 Docs, dependencies, cfg branches | Close-out | Review checklist |

## Note for later: NVMe KV (postponed by the owner on 2026-12-02)

Not in v2.5. Short list of what to check when it comes back:
- Key size: the SNIA Q&A says the current implementation limits the key to 16 bytes, passed inside the NVMe command, although the key length field can describe up to 255 bytes. A SNIA slide deck lists 32 bytes. Both are under the 33-byte `ObjectId`, so a key map (hash of the ID, or split key, with a collision check on the value) is needed. Check the ratified Key Value Command Set 1.0e text and the device's Identify data before design. (MEDIUM)
- Value size: up to 4 GB by the Q&A, but also limited by MDTS. A pack does not fit; the unit would be a chunk record. (MEDIUM)
- List and iterate order: not verified; do not assume order.
- Simulator: NVMeVirt is a Linux kernel module (kernel 5.15 or higher recommended), needs memory reserved at boot with `memmap=` and a reboot, is not compatible with IOMMU, needs at least 2 cores, and builds one device type at a time (README). It cannot run in OrbStack containers or on GitHub-hosted runners without such control. Its KV mode is listed only as a build option; its completeness was not verified. No user-space KV emulator was found. Linux sends KV commands only through passthrough (io_uring `OP_URING_CMD` or `NVME_IOCTL_IO64_CMD`). (MEDIUM)
- Simulator fidelity: a simulator timing model is not a device; do not decide on its latency numbers.

## Sources

Code and project (HIGH, read in this session):
- `crates/chunk-store/src/pack_io.rs`, `crates/chunk-store/src/lib.rs` (put, touch, gc_group, punch order), `crates/chunk-store/src/mem.rs`, `crates/chunk-store/src/sync.rs`
- `.planning/PROJECT.md`, `docs/design/chunk-store.md`, v2.3 Phase 25 pre-registration practice (`.planning/milestones/v2.3-phases/25-prolly-format-and-layout/`)

External (MEDIUM unless marked):
- AWS S3 conditional writes: https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html
- AWS S3 strong read-after-write consistency (December 2020): https://aws.amazon.com/blogs/aws/amazon-s3-update-strong-read-after-write-consistency
- AWS S3 Express One Zone append limits: https://docs.aws.amazon.com/AmazonS3/latest/userguide/directory-buckets-objects-append.html
- Cloudflare R2 conditional operations: https://developers.cloudflare.com/r2/api/s3/conditional-operations/
- MinIO conditional write blog (LOW for current behaviour; the AIStor compatibility page lists only If-Match): https://www.min.io/blog/leading-the-way-minios-conditional-write-feature-for-modern-data-workloads and https://docs.min.io/aistor/developers/s3-api-compatibility/
- Google Cloud Storage request preconditions (LOW for S3 interop behaviour): https://docs.cloud.google.com/storage/docs/request-preconditions
- OVHcloud conditional writes: https://docs.ovhcloud.com/en/guides/storage-and-backup/object-storage/s3-conditional-writes
- Apache arrow-rs object_store conditional put discussion: https://github.com/apache/arrow-rs/issues/6285
- SNIA NVMe KV Q&A: https://snia.org/blog/2020/nvme-key-value-standard-qa
- NVM Express Key Value Command Set 1.0e (not read in full): https://nvmexpress.org/wp-content/uploads/NVM-Express-Key-Value-Command-Set-Specification-1.0e-2024.07.01-Ratified.pdf
- NVMeVirt README: https://github.com/snu-csl/nvmevirt
- linux-nvme thread on KV passthrough: https://lists.infradead.org/pipermail/linux-nvme/2023-August/041702.html

Not verified: S3 per-prefix request rates and 1,000-key list and batch-delete page sizes (stated from general knowledge, MEDIUM-LOW); GCS conditional create through the S3 interop layer; MinIO `If-None-Match` in current releases; NVMe KV list ordering.

---
*Pitfalls research for: SliceFS v2.5 storage backends (local FS, S3, in-memory fault mock)*
*Researched: 2026-12-02*
