# Phase 41: Mount SliceFS on the new store - Context

**Gathered:** 2026-12-04
**Status:** Ready for planning

<domain>
## Phase Boundary

SliceFS keeps all its data and metadata in `storage-engine` (design C, `docs/design/adr/0001-storage-design-c.md`), on the local disk (`SharedDir`) and on S3 (`storage-s3`, only the S3 emulators VersityGW and RustFS; no AWS account). Each machine writes its own branch under a writer lease; other machines mount that branch read-only. The write log stays a local journal per host (D1/D2). Requirements: INT-01 to INT-07. Out of scope: real AWS runs, the remote write log, a local index cache (unless the limits below fail), the baseline runs of Phase 37 (deferred to before Phase 43).

</domain>

<decisions>
## Implementation Decisions

### Store format
- One engine format for the local disk and for S3. FORMAT gets a new number (10) and an `incompat` flag; the chunk-store pack, `.idx`, `.run`, MANIFEST and TRUST files and the `segments/` head log leave the store. — **Reversibility:** one-way — the on-disk layout and the crash tests change; old stores cannot be read by the new code.
- No migration tool. A store with an older FORMAT is refused at open with a clear message that names the format number. — **Reversibility:** one-way — no users exist (owner: no store backward compat); a copy tool can still be added later if needed, but old stores are not readable in place.

### Where the code joins
- The `ChunkStore` public API stays and becomes a front over the engine `Writer` and `Reader`, so `metadata`, `prolly` and the FUSE code change little. — **Reversibility:** costly — many call sites in metadata and slicefs-cli depend on the shape of this API.
- SliceFS keeps its own trees: SFM1 file manifests, prolly nodes and `slicefs-commit-v1` objects are stored as engine objects (`put_node` with typed refs). A SliceFS `Refs` implementation tells the engine collector which links to follow; commit parents are weak links and are not followed. — **Reversibility:** costly — the object kinds and their ref lists are persisted in packs.
- Cleanup uses only the engine collector (`storage_engine::collect`), which is safe with many machines. The old metadata mark and the chunk-store sweep (`gc_begin`, `gc_finish*`, punch, compaction, `OnlineGc`) are deleted. — **Reversibility:** costly — the GC protocol records (gc/, tombstones) are persisted and shared between machines.

### Refs and build
- A SliceFS branch is an engine branch; a SliceFS tag is an engine tag (create-once, delete leaves a tombstone, 24 h grace). Pins and temp refs are engine tags with the reserved prefixes `pin/` and `tmp/`; SliceFS keeps their `expires` and deletes them when they expire. The old registry checkpoint inside the segment `RootUpdate` goes away. — **Reversibility:** costly — ref names and records are persisted in the `name/` and `branch/` spaces and read by other machines.
- S3 support comes in through a cargo feature `s3` on `slicefs-cli`, off by default. `scripts/storage-s3/check-daemon.sh` keeps checking the default build (no aws, tokio, rustls or hyper); a second CI build checks that the `s3` build compiles and passes its tests. — **Reversibility:** costly — release builds and the daemon dependency rule depend on it.

### Mount behavior
- A writable mount writes the branch named after the host name by default; `--branch NAME` overrides it. If another live writer holds the branch, the lease refuses the mount with a clear error (BranchBusy).
- A read-only mount of another machine's branch follows new commits: it checks the branch head every N seconds and shows new commits. The interval is a mount option with a default chosen in planning. An open file handle keeps reading the commit it was opened on (the reader holds that commit), so a reader never sees a file change under an open handle.

### Owner decisions after research (2026-12-04)
- Ref CLI on the new store: the core set works (root create, list, delete, log, commit, pin add/rm, clone through a new engine fork/adopt API). Properties are written once at creation into `Commit.note`. `root set/unset` and changing `default` are refused on the new store until someone needs them. — **Reversibility:** costly — the ref records are persisted and read by other machines.
- FORMAT lives in a create-once tag `sys/format` (no engine change). — **Reversibility:** one-way — store identity; a store made with it is read this way.
- A `--force-takeover` mount option exists. It is a per-call flag of `open_branch`, never a store-wide `expire` of 0. It prints a clear warning; the old writer loses only its unpublished data. — **Reversibility:** costly — a user-visible option.
- Limits: peak RSS below 512 MiB (the Linux cap of the crash runs) and the open of a 10 GB store below 10 s. If either fails, a local index cache comes into this phase. A fixed, bounded 32 MiB pack buffer is allowed under INT-07 (the rule is about memory of O(file size)).
- The requirement texts that the locked decisions made impossible are amended (INT-01, INT-02, INT-03, INT-05; ROADMAP Phase 41 criteria 1, 2, 4): the 2 punch fault switches are retired, 11 switches are re-targeted to the engine fault backend, tests of deleted features are listed, and Idx, Run, Manifest and Trust files leave the store.
- Amendment (2026-12-04, planning, technical necessity): temp refs (`tmp/`) are engine **branches**, not tags, because an engine tag is create-once and a temp mount takes writes. Pins stay tags under `pin/`. — **Reversibility:** costly — ref names are persisted; no store exists yet.
- **Owner order, 2026-12-04 (after plan 41-05 merged):** SliceFS keeps switchable hashes, the `rehash` command and chunk sizes up to 16 MiB. PR #319 (plan 41-05) is reverted. On the new engine: one hash per store (SHA-256 or BLAKE3), chosen at create and kept in the `sys/format` record together with the chunk profile; engine object ids carry the hash kind and the engine checks objects with the store's hasher; `slicefs rehash` writes a copy of the store with the other hash (and/or another profile). Chunks up to 16 MiB: engine max object 16 MiB, packs grow to at least 64 MiB for big-chunk profiles, `seals_in_flight` stays 2, peak RSS stays below 512 MiB (a test checks it with 16 MiB chunks). This supersedes the removal of SHA-256 stores, non-default profiles and rehash in the earlier amendment. — **Reversibility:** one-way — the format record and object id encoding are persisted.
- Issue #313 (a crashed machine waits up to 15 min to remount its own branch) is fixed in this phase: same-host takeover without a wait (lease id in the local journal's writer list, the BranchLog flock held, a host id, and no lease renew within the last `renew` seconds), a progress message while it waits, and tests. (The fourth condition, no renew within `renew`, and the watch that it gave are superseded by the owner decision of 2026-12-05 below.)
- **Owner decision, 2026-12-05 (#313, liveness proof of a lease, plan 41-35):** The lease records a liveness proof that a copy cannot fake. At open: (1) same running kernel AND same lock file (device + inode) AND this process holds that file's flock → the old writer is dead → take over at once, no wait; (2) same machine, other boot (the machine restarted) → all processes of the old kernel are dead → take over at once; (3) anything else (other machine, copied folder, unknown) → wait `expire` as before, or `--force-takeover`. The renew-time condition and the `renew + poll` watch for own writers are removed; a shorter `renew` was rejected as a cure of symptoms. Sources: Linux boot id `/proc/sys/kernel/random/boot_id`, machine id `/etc/machine-id` (fallback `/var/lib/dbus/machine-id`); macOS `kern.bootsessionuuid` (sysctl) and `IOPlatformUUID`. If a source is missing, that row does not apply (row 3); never guess. Security (the proof must be useless for any other task): no raw machine id, boot id, device or inode goes into the store or a log; the lease keeps only keyed one-way BLAKE3 `derive_key` digests under a SliceFS context string (`slicefs 2026 lease liveness v1`), salted with the store id and the branch name, so a digest cannot link a machine across stores or branches: `machine = H(machine_id, store, branch)` and `kernel_file = H(machine_id, boot_id, dev, ino, store, branch)`, compared by recomputing locally. The journal home must be on a local file system (a flock over NFS is not reliable). — **Reversibility:** costly — the lease record is persisted and read by other machines (no store exists yet, so its format changes with no migration). (Superseded in part by the planning amendment of 2026-12-06 below: row 1 and the digests `kernel_file` and `kernel` have no machine id, row 2 waits one renew first, the machine id can come from a configured file, and the delete paths use the same rule.)
- Amendment (2026-12-05, planning of 41-35, technical necessity): the lease has a third digest `kernel = H(machine_id, boot_id, store, branch)`, with the same context prefix and salt. With only `machine` and `kernel_file`, "other boot" (row 2) and "same boot, other lock file" (a folder copied to another path of the same machine, row 3) look the same: equal `machine`, other `kernel_file`; taking over at once there would evict a live writer through a copy. Row 2 is equal `machine` and other `kernel`. The store id is the header `node` id; a store with no node id gives row 3. — **Reversibility:** costly — same record. (Superseded in part by the planning amendment of 2026-12-06 below: `kernel` has no machine id.)
- **Planning amendment, 2026-12-06 (owner-approved direction on #313, plan 41-35):** Containers often have no `/etc/machine-id`, so the quick takeover after `kill -9` must not need one. (1) Row 1 needs no machine id. The proof is the boot id, the device and inode of the journal lock file, and the flock of that file, which the opener holds. `kernel_file = H(boot_id, dev, ino, store, branch)` (owner direction). Planning choice, not in the owner request: `kernel = H(boot_id, store, branch)` also has no machine id, so a lease from a host with no machine id still has `kernel`. The boot id is random for each boot, so it alone names one running kernel. Containers of one kernel share the boot id; a copied journal folder has another inode, so it stays row 3. (2) Row 2 (same machine, other boot) uses a machine id from `/etc/machine-id` (fallback `/var/lib/dbus/machine-id`; macOS IOPlatformUUID), else from a configured file: the global CLI option `--machine-id-file PATH`, else the environment variable `SLICEFS_MACHINE_ID_FILE` (the option wins; the system id wins over both). The file holds 32 hex digits, with the rules of `/etc/machine-id`. It must be outside the store and outside the journal folder (canonical paths); else the command stops with a clear error. SliceFS never makes this file, so a copied journal folder never carries the id. A malformed file is an error, never a silent row 3. With no machine id, row 2 does not apply (row 3). Only the CLI reads that one variable; the engine reads none. (3) Before a takeover on row 2, the opener watches the branch record for one renew and one poll. A change of the record (a live writer, for example a clone with the same machine id on another host) gives BranchBusy, never a takeover. (4) One liveness rule: the expiry sweep, `root keep` and `root delete` take the journal lock and use the same `judge` and the same watch. A lease proven dead (row 1, or row 2 after the watch) is ended (its committing tag finished, the lease cleared by compare-and-swap, as the collector does) and counts as dead there. Any other lease counts as live, as before (the collector ends it after `expire`). The ignored test `a_crashed_temp_mount_is_removed_by_the_expiry_sweep` becomes a test of plan 41-35. Planning choice: `root list` keeps showing the lease record (a listing writes nothing, takes no lock and does not wait), and the engine code of `branch_leased` and `delete_branch` does not change (the rule sits in `BranchLog::end_dead_leases` and `RefMap`). (5) Unchanged: the store keeps only keyed BLAKE3 `derive_key` digests salted with the store id and the branch, never a raw id; this holds for the configured id too. Planning choice (the owner left it open): the Docker test image gets no machine id; the kill-remount step checks that and proves row 1 in a container with none. — **Reversibility:** costly — the lease record (its digests and their inputs) is persisted and read by other machines (no store exists yet, so it changes with no migration); the option and the variable are user-visible names.

### Decided autonomously
- [Locks] Q: "How do engine locks fit the lock ranks?" → Selected: "Engine locks rank below Rank::Store; no engine call runs while a Rank::Store lock is held; a debug check enforces it" — internal code, no persisted state.
- [Order of PRs] Q: "In which order does the work go?" → Selected: "1 chunk-store over the engine, 2 metadata objects, 3 head and segments become branch commits, 4 mount lock becomes the writer lease, 5 S3 in the mount, 6 two-machine Docker test; one component per PR" — only the order of work.
- [Faults] Q: "How do the MemIo fault tests move?" → Selected: "Each MemIo fault switch of the Phase 37 inventory moves to the in-memory backend of crates/storage, each with a test that fails when the fault is removed" — test code only.
- [Two-machine test] Q: "How is it built?" → Selected: "Docker Compose: two SliceFS containers plus VersityGW, then again with RustFS; runs on main and by hand" — a test script.
- [Open time and memory] Q: "Add a local index cache now?" → Selected: "No; measure open time and peak memory first, add a cache only if the Phase 41 limits fail" — can be added later with no format change.
- [Options] Q: "What happens to `--compression` and `--cache-size`?" → Selected: "`--compression` maps to the engine zstd setting (a Tuning field); `--cache-size` stays accepted with a warning that it has no effect until a cache exists" — CLI options of an unreleased format, cheap to change.
- [Write log] Q: "Which write log?" → Selected: "storage_engine::BranchLog (a local FileJournal per branch, set aside when another writer superseded it)" — matches D1/D2 and exists already.

### Claude's Discretion
- The default poll interval of a read-only mount that follows new commits.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `crates/storage-engine`: `Store::new(Arc<dyn SharedPacks>, Arc<dyn Values>, scratch)`, `Writer::open_branch` (lease, BranchBusy), `put`, `put_node`, `commit` (branch CAS), `publish` (create-once tag), `Reader::open_branch`/`open_tag`, `get`, `get_many`, `walk`, `BranchLog` (local journal, `replay`, `set_aside`), `collect` with `CollectOptions` (grace, tombstone_grace 24 h), trait `Refs`.
- `crates/storage`: `SharedDir` (local) and `MemStore`; `crates/storage-s3`: `S3Store::connect` for `s3://BUCKET/PREFIX` (private tokio runtime, blocking API).
- `crates/storage-cli/src/main.rs:128-160`: the backend choice (`s3://` vs a directory) to copy into the mount.
- `scripts/storage-s3/emulator.sh` and `.github/workflows/storage-s3.yml`: the emulator lane.

### Established Patterns
- Leaf chunk IDs already match: the engine uses `Blake3_256` and chunk-store's `ChunkProfile` 4/8/32 KiB (`storage-engine/src/pack.rs:45`, `build.rs:15`). SHA-256 stores and non-default chunk profiles are not supported by the engine (`docs/design/storage-backends.md:124`).
- Lock ranks: `crates/chunk-store/src/sync.rs:205-265` (`Rank::Store = 6`, debug checker); LOCK-01: no fsync under the store lock on put and read paths.
- Metadata nodes are chunk-store objects named by manifest-root `ObjectId` (`crates/metadata/src/store_io.rs`); commits are `slicefs-commit-v1` with weak parent links (`commit.rs`).
- Benchmarks and mounts run only in Docker (OrbStack); never mount on the macOS host.

### Integration Points
- `ChunkStore::open` (`crates/chunk-store/src/lib.rs:1673`), called from `crates/metadata/src/store_io.rs:194`.
- Head and registry: `crates/metadata/src/segment/`, `registry.rs`, `wal/`; mount lock: `crates/metadata/src/mount_lock.rs`, used in `crates/slicefs-cli/src/mount.rs:141`.
- FORMAT: `crates/slicefs-cli/src/header.rs` (`FORMAT_NUMBER = 9`), spec in `docs/design/store-format.md`.
- GC entry points to replace: `crates/metadata/src/gc/mod.rs`, `crates/chunk-store/src/lib.rs:2278-2564`.

### Known constraints (from the advisor review and the scout)
- `slicefs-cli` must still pass `check-daemon.sh` in its default build.
- `Writer::seal` uploads a whole pack (up to 32 MiB) while it holds the writer's `open` mutex (`storage-engine/src/writer.rs:493-560`); integration must never call the engine under a Rank::Store lock, and may need to move the upload out of that mutex.
- Design C peaked at about 415 MB RSS in the S3 w1 bench; every writer holds a pack buffer up to 32 MiB; `Writer::open` and `refresh` read every pack table (about 1 min at 1 TB); `Commit.packs` is an unbounded list in the branch record. These must be checked against criterion 4 (bounded memory) and QUAL-02 (no local speed loss, median 2%, p99 5%).

</code_context>

<specifics>
## Specific Ideas

- All S3 work and tests use the AWS SDK against the emulators only; the owner has no AWS account (2026-12-04).
- Clients see only complete commits; a missing pack is Corrupt, never "not found" or empty data; content-addressed objects need no locks (owner decisions, 2026-12-03).
- Unfinished multipart uploads are left to a bucket lifecycle rule (S3-03).

</specifics>

<deferred>
## Deferred Ideas

- A local index cache for faster open on large stores (only if the limits fail).
- A remote write log (store-durable fsync on S3).
- Runs against real AWS S3.

</deferred>
