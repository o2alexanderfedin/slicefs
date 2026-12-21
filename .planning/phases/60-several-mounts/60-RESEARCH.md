# Phase 60: Several mounts: one process, per-root gate, log and lock - Research

**Researched:** 2026-12-19
**Domain:** FUSE session hosting (vendored fuser 0.19 on Linux pure-rust mount and on macOS FUSE-T/FSKit), the `ctl/` request spool, the engine many-writers protocol (leases, hits, collector)
**Confidence:** HIGH for the code facts and the FSKit probe; MEDIUM for the proposed design (it needs owner choices on four one-way doors)

## Summary

Most of the "per-root" state already exists. Each writable mount opens its own engine `Store`, `Writer` (lease in the branch record), branch journal `local/<key>.journal` with its flock `local/<key>.lock`, and its own `SliceFsFilesystem` with its own commit gate, head lock, dirty budget, flusher, commit timer and renew thread. So MULTI-02 (a commit of A does not stop B) and the per-root write log come almost free, if two `start()` setups live side by side in one process. What stops two mounts today is only the host-level part: `ctl::prepare` refuses when `ctl/mounted.lock` is held, the request thread (`slicefs-ctl`) is bound to one file system, `run_mount` serves one session and installs process-wide signal handlers, and `unmount --store` waits for the whole process.

Two things do NOT come free. (1) **"Stored once" (MULTI-01 criterion 2):** each `Writer` has its own index of places, and a put of root B never finds a pack that root A wrote after B opened (the store-index lookup re-lists only on a lost run). So two writers in one process store a file twice. The engine protocol already says that a hit on a durable pack of another live writer is safe (attack A21 in `storage-many-writers.md`), so the fix is an in-process, advisory "sibling lookup": on a miss, B asks the other writers of the same store in the process for a durable pack of the object, then uses the existing `load_pack` path. No on-disk change. (2) **The process model:** the first `slicefs mount` becomes the store process (host); a later `slicefs mount` of the same store joins it through the `ctl/` spool with a new request op. This touches the public CLI contract and the control protocol: owner decisions.

A probe on this host proved that two FUSE-T FSKit volumes work in one process (each gets its own `go-nfsv4 --backend fskit` child), and that one can unmount while the other keeps serving. The same probe in the `run.sh` Docker image proved the same on Linux FUSE. It also found two sharp edges on macOS: (1) a mount point given through the `/tmp` symlink makes the FUSE-T helper think the mount "disappeared" and that volume dies in 1-2 s (a mixed-path run separated the cause); (2) SliceFS's own `fuset_watch` ends **every** `go-nfsv4` child of the process when its mount goes away, so today the unmount of one root would kill the FUSE-T server of every other root. A joined mount must send the canonical path, and the watcher must end only the child of its own mount point.

**Primary recommendation:** Add a host object (`StoreHost`) that owns `ctl/`, the request thread, the signal stop, one collector thread and a registry of mounts. Keep `start()` as the per-root setup (gate, log, lease unchanged). Let a later `mount` send `Op::Mount` through the spool and stay in the foreground as a proxy of its own mount. Add the engine sibling lookup for cross-root dedup. Add the GC guard in the collector `ReaderCheck` and in `gc_with`. Change nothing in the shared store.

## User Constraints

No `60-CONTEXT.md` exists (no discuss step ran). The constraints below are copied from `.planning/ROADMAP.md` (v2.8 section, Phase 60 entry), `.planning/REQUIREMENTS.md` and the owner memory; treat them as locked.

### Locked (owner, roadmap v2.8)
- "store format 11 is frozen. Each layout change needs a read path for old stores, and the format-11 fixture check of Phase 52 must pass." [VERIFIED: .planning/ROADMAP.md v2.8 constraints]
- "Tests use virtual time (the injected `Clock`), not fixed real waits. The memory of the daemon for one file stays bounded. Each optimization is injectable through `App`. Linux FUSE tests run only through `scripts/docker-linux-test/run.sh`. Speed numbers come from interleaved A/B runs, not from a quiet machine. Each docs page goes through `af:plain`." [VERIFIED: .planning/ROADMAP.md]
- Phase 60 = MULTI-01, MULTI-02, MULTI-05, plus the interim guard "while more than one root is mounted, no GC runs, by timer or by request" (it stays until Phase 61). [VERIFIED: .planning/ROADMAP.md Phase 60]
- Gate: "A mount of one root alone works as before. The format-11 fixture check and the Linux pjdfstest run pass." [VERIFIED: .planning/ROADMAP.md Phase 60]
- "Phases 60 and 61 change `--help`, the mount options and the data that `slicefs report` reads. Each change updates `commands.md` and `troubleshooting.md` in the same PR (the Phase 59 check fails if not)." [VERIFIED: .planning/ROADMAP.md boundaries]
- Option (a) of #92: one process per store, several mount points; option (b) (several processes that write one store) is "Not in this milestone". [VERIFIED: .planning/ROADMAP.md, gh issue 92]

### Claude's discretion (research recommends; see Architecture)
- How the later `mount` reaches the running process (spool op vs socket), the module split, the guard hook points, the test files.

### Deferred (OUT OF SCOPE: Phase 61 or later)
- MULTI-03 GC cut (the guard replaces it for now), MULTI-04 per-root crash replay tests, MULTI-06 unmount/signal behavior as a requirement, MULTI-07 `root list` mount points, MULTI-08 `report` per mount.
- #92 option (b), #654 write path W0, #688, #155, NVMe.

## Project Constraints (from CLAUDE.md and owner memory)

There is no `CLAUDE.md` in the repository root. The user-level `~/.claude/CLAUDE.md` asks only "avoid doing things with little to no value". The owner memory adds rules that apply here:
- Store compat since v2.6.0 (format 11): every format or layout change needs a read path or a conversion and an owner OK.
- No whole file in RAM: per-file daemon memory stays bounded.
- DI composition root: `Config` + `App` + one store factory, no globals; optimizations injectable.
- Virtual time in tests (injected `Clock`), bounded wait loops (each wait loop has a timeout).
- Linux FUSE tests in OrbStack Docker through `run.sh`; FUSE-T/FSKit tests on the host with fresh mount names and short timeouts.
- Docs via `af:plain`; never mention licensing in public text; never name the owner's work-side projects (say "a program that embeds SliceFS"); no e-mail in the repo.
- Merge gate: `gh pr checks N` exits 0; PR head contains current develop; commit trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- A flake seen once gets a fix or an issue the same day.

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| MULTI-01 | Roots A and B of one store can be mounted at the same time, served by one process. Writes in both are correct, and a file written in both is stored once. | Host + join design (Pattern 1, 2); FSKit and Linux two-session probes (verified); watcher fix and canonical mount point (Pattern 9, Pitfall 1); engine sibling lookup for "stored once" (Pattern 4) |
| MULTI-02 | A commit of root A does not stop writes to root B. | Gate, head lock, commit lock are per `SliceFsFilesystem` already; only `SharedDir.packs` is shared (one pack write at a time). Test parks A at `Pause::CommitGateReleased` (Pattern 5) |
| MULTI-05 | A second writable mount of the same root fails with a clear message. A read-only mount of a snapshot runs next to the writable mounts. | Registry check by ref ID before the branch open; the journal flock and lease give `busy_text` as the second fence; tag/pin mounts join as read-only roots (Pattern 3) |
| (guard) | While more than one root is mounted, no GC runs, by timer or by request. | `ReaderCheck` closure of `collect_loop`; a check in `gc_with` next to `refuse_beside_readers` (Pattern 6) |
</phase_requirements>

## Architectural Responsibility Map

The tiers of a web app do not fit a file system daemon; the map uses the tiers of SliceFS.

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| FUSE session per mount point | Host process (`StoreHost`, one thread per session) | vendored `fuser` (`Session::new` + `run`) | fuser has no process-wide session state except an ID counter; each session owns its device fd |
| Join a running store process | `ctl/` spool (client in `slicefs mount`, server thread in host) | `run_mount` role choice | The spool already has auth (0700 dir, owner uid), liveness (`server.lock`) and a schema |
| Commit gate, head lock, write log, dirty budget | Per root (`SliceFsFilesystem`, `BranchLog`) | — | Already per instance; no change |
| Per-root writer fence | Engine lease in `branch/<name>` + journal flock `local/<key>.lock` | Host registry (clear message) | The lease is the only cross-machine fence; the registry only words the refusal |
| Cross-root dedup of fresh data | Engine `Writer` (sibling lookup, advisory) | `App` (gives the shared sibling set; injectable) | Hits must keep the engine rules (durable pack, noted for the collector) |
| GC guard | Host (collector `ReaderCheck`) | `slicefs gc` command (`gc_with`) | Timer GC is in-process; request GC is another process and needs a cross-process count |
| Signals, abort hook, allocator tune | Host process (once) | — | `signals::install` says "Call this only once in a process" |
| Shared store layout | Engine (format 11) | — | Not changed by this phase |

## Standard Stack

No new external crate. Everything is in the workspace.

### Core
| Component | Version | Purpose | Why |
|-----------|---------|---------|-----|
| `fuser` (vendored, `vendor/fuser`) | 0.19.0 + 6 local patches | FUSE sessions | `[VERIFIED: vendor/fuser/Cargo.toml version = "0.19.0"; vendor/fuser/PATCHES.md]` |
| `storage_engine` | workspace | leases, writers, collector | many-writers protocol already proven (`docs/design/storage-many-writers.md`) |
| `ctl.rs` spool | schema 1 | request channel | `[VERIFIED: crates/slicefs/src/ctl.rs:80-90]` |

Mount implementation selection: Linux uses fuser's pure-rust mount (no libfuse) unless the `libfuse` feature is on; macOS links libfuse2 (FUSE-T's `libfuse-t` through the `.pkgconfig/fuse.pc` shim). `[VERIFIED: vendor/fuser/build.rs; .pkgconfig/fuse.pc; .cargo/config.toml]`

**Installation:** none.

## Package Legitimacy Audit

No external package is added in this phase. Packages removed: none. Packages flagged: none.

## Architecture Patterns

### System Architecture Diagram

```
 slicefs mount --store S /mnt/a          slicefs mount --store S --root B /mnt/b
            |                                         |
            v                                         v
   role choice (probe ctl/server.lock,      role choice: server.lock live -> JOIN
   ctl/mounted.lock)                                  |
            | no live host -> HOST                    | write ctl/<uuid7>.req  {op: mount, mountpoint (canonical),
            v                                         |   per-root options, client pid, mnt-ns id}
   StoreHost::open (ctl::prepare: 0700 dir,           v
   cleanup, mounted.lock + server.lock)     +---------------------------------------------+
            |                               | slicefs-ctl thread (host)                    |
            v                               |  claim .req -> .running                       |
   registry: [mount A] ------------------>  |  Mount op -> spawn thread "mount-<n>":        |
            |                               |    registry check (root already writable?)    |
            v                               |    start(): branch open (lease, journal),     |
   start(A) -> Session(A) thread            |    replay, fs B, flusher, commit timer        |
     FUSE requests -> fs A (gate A)         |    Session::new(B) -> reply .res (lines,id)   |
                                            |  Commit op -> route by sel to fs X           |
   one collector thread  <-- guard: skip    +---------------------------------------------+
   while registry has > 1 root                        |
            |                                         v
            v                               client prints lines, installs its signal stop
   engine Store/Writer per root  <--- sibling lookup (durable packs of other writers, advisory)
            |
            v
   shared store (pack/, branch/, lease/, gc/) -- format 11, unchanged
   local/<key>.journal + <key>.lock per root;  ctl/mount-<id>.lock + mount-<id>.end per mount

 end of mount B: session ends -> Started::stop (final commit, lease back) -> write ctl/mount-<id>.end
   -> free ctl/mount-<id>.lock -> client sees free lock, reads .end, prints, exits with its code
 end of last mount: host sets closing (joins refused), frees mounted.lock/server.lock, exits
```

### Recommended Project Structure
```
crates/slicefs/src/
├── store_host.rs   # NEW: StoreHost (ctl locks, request thread, registry, collector, guard, signal stop)
├── mount.rs        # start() stays the per-root setup; run_mount chooses HOST or JOIN
├── ctl.rs          # Op::Mount / Reply::Mounted; per-mount lock + end record; Commit routed by sel
├── collector.rs    # guard folded into the ReaderCheck closure
├── gc.rs           # guard check in gc_with
├── unmount.rs      # --store waits for the per-mount lock of the mount point when one exists
├── signals.rs      # on_stop iterates the registry
└── fuset_watch.rs  # macOS: end only the go-nfsv4 child of its own mount point
crates/storage-engine/src/
├── writer.rs       # locate(): sibling lookup after map/bases/store index
└── store.rs        # Store gets an optional shared sibling set (in-memory only)
crates/slicefs/src/app.rs  # AppBuilder knob: share the sibling set per store location (default on)
```

### Pattern 1: One host per store, roots as entries
**What:** `StoreHost` is made by the first mount. It runs `ctl::prepare` once (today `start()` calls it, `[VERIFIED: crates/slicefs/src/mount.rs:1191-1194]`), owns `server.lock` and `mounted.lock`, the one `slicefs-ctl` thread, and `Mutex<Registry>` of entries `{mount_id, ref_id, engine_name, kind, writable, mountpoint, Arc<SliceFsFilesystem>, SessionStop}`. `start()` keeps everything else (branch open, replay, fs, flusher, timer, renew, follower). The fields that move out of `Started` into the host: `ctl_lock`, `mount_record` ownership of the dir, the collector thread, and the request thread (today `ctl::start_server(app, &started.fs, …)` binds the thread to one fs `[VERIFIED: crates/slicefs/src/ctl.rs:322-348]`).
**Keep a single-mount wrapper:** `start()`/`Started::stop()` are public and used by a program that embeds SliceFS and by many tests. Keep `start()` working alone (it makes a private host for one root), so single-root behavior and the embedding API do not change (gate: "A mount of one root alone works as before").
**Lock rule:** the registry mutex is a leaf; it is never held across `start()`, a FUSE callback, a commit or any I/O.

### Pattern 2: Join through the spool (recommended over a socket)
**What:** a new `Op::Mount { mountpoint, args, client_pid, mnt_ns }` and `Reply::Mounted { mount_id, lines }`. The ctl thread claims the request and hands it to a new thread per mount, because a start can take minutes (a branch open that waits for a dead writer's lease, a large replay) and the single ctl thread must keep serving `root commit`. That thread keeps the `.running` file until it writes `.res` (the client treats "no `.req`, `.running`, `.res`" as gone `[VERIFIED: crates/slicefs/src/ctl.rs:957-980]`).
**Why the spool:** it already has the owner check (`check_owner`, dir mode 0700), symlink-safe opens (`O_NOFOLLOW`), a body cap (`MAX_BODY = 1 << 20`) and liveness by flock. #87 proposed a socket; v2.4 chose the spool ("The spool never uses inotify or a socket: a socket transport is #87" `[VERIFIED: crates/slicefs/src/ctl.rs:60]`). The join latency is one or two polls (`POLL = 200 ms`), which is fine for a mount.
**Client after the reply (recommended, keeps today's contract):** the joined `slicefs mount` stays in the foreground until its own mount ends, prints the start lines it got in the reply, installs its own signal handler whose stop is `try_soft_unmount(<its mount point>)` (an OS unmount ends the session in the host; no protocol needed), polls `ctl/mount-<id>.lock` (shared try) while `server.lock` is live, then reads `ctl/mount-<id>.end` (final commit result, temp-ref line) and exits with that code. If `server.lock` goes free first: "the store process ended before this mount ended; the next mount replays its write log", exit 1.
**Role choice race:** two first mounts at once. `prepare` takes `server.lock` and `mounted.lock` with a 250 ms retry `[VERIFIED: crates/slicefs/src/ctl.rs:94-95, 263-286]`. The loser gets "held by another process"; it must probe again and join. Bound the loop (for example 10 s, real time: these are real processes) and print what it waits for.
**Host end race:** when the last session ends, the host sets `closing` under the registry lock before it frees its locks; a join that arrives after that gets "the store process of S is ending; run the mount again", and the client retries the role choice (bounded).

### Pattern 3: Per-root lock and MULTI-05 message
- The per-root writer fence already exists: `DirHome::lock` takes `local/{key}.lock` and maps `WouldBlock` to `Error::BranchBusy` `[VERIFIED: crates/storage-engine/src/branch_log.rs:98-110]`. A second `start` of the same branch in the same process already gets it: the test `a_writable_mount_is_fenced_by_its_lease_and_holds_its_mounted_lock_until_stop` asserts `assert_eq!(err, crate::lease::busy_text(&host), "{err}")` after a second `start_known` of the same branch `[VERIFIED: crates/slicefs/src/mount.rs:2474-2475]`. The user text today: `"branch {branch} is held by a live writer; use --branch to mount another branch, or stop that mount"` `[VERIFIED: crates/slicefs/src/lease.rs:150-152]`.
- Add a registry check in the host before the branch open: a writable root that the host already serves is refused with a message that names the mount point (proposed: `root <name> is already mounted writable at <mountpoint> by this store process; a root has one writable mount; unmount it first, or mount a tag of it read-only`). Also refuse `--force-takeover` for a root the host itself serves (else the process takes the lease from itself).
- A tag or pin mount (`Target::Held`, no lease, a hold reader) and `--commit --temp` mounts join as entries. `--read-only` branch mounts and mounts of a store this release can only read take no `ctl/` lock today `[VERIFIED: crates/slicefs/src/mount.rs:1184-1194]` and need no change: they keep running in their own process.

### Pattern 4: Engine sibling lookup (MULTI-01 "stored once")
**Finding:** a put goes `State::hit` → `map_hit` → `locate` (dedup map, base snapshots, store index) `[VERIFIED: crates/storage-engine/src/writer.rs:1281-1360]`. The store index re-lists only on `Probe::Lost`; a `Miss` returns `None` `[VERIFIED: writer.rs index_find]`. A branch writer with no store index reads all tables at its open and calls `refresh` only on a miss of a read, a pin or a relocate `[VERIFIED: writer.rs:1150-1163]`. So root B never hits a pack that root A wrote after B opened.
**Safety basis:** "A21 | A writer had a hit in a pack of another writer that is not published. That one dies. | Safe: its pack is condemned like any other, and the first writer saves it." and "Only a pack without `.new` gives dedup hits. Thus each hit is durable." `[CITED: docs/design/storage-many-writers.md:536, 576]`. A commit names its hit packs: `fresh` = hit packs + own packs `[VERIFIED: crates/storage-engine/src/writer.rs:2272-2276]`.
**Design:** `Store` gets `siblings: Option<Arc<Siblings>>` (in memory). `App` hands the same `Arc` to every `Store` it opens for one canonical store location (injectable knob; default on). Each `Writer` registers a weak handle at open and leaves at close. In `locate`, after the store index misses, ask each sibling (excluding self) for a pack that holds the id among its packs whose upload finished; release the sibling's lock before the next step; then run the existing `load_pack` (reads the table from the store, which proves the pack is there and applies the condemned/doomed rules). Memory: no copy of entries, so O(1) extra per writer. Lock order: never hold the own `state` while taking a sibling `state`.
**What it does not cover:** an object that is still in A's open pack in RAM is not durable; B stores its own copy. The collector removes such duplicates later ("Two writers that store the same object only waste space; the collector drops the copy later" `[CITED: storage-many-writers.md:22-24]`). The test for "stored once" must make A's data durable first (fsync of the file or a commit of A), then write in B.

### Pattern 5: MULTI-02 test shape
Per-root parts: `commit_gate: Arc<raw::RwLock<()>>`, `head_lock`, flusher, `dirty_budget` are fields of `SliceFsFilesystem` `[VERIFIED: crates/slicefs/src/filesystem.rs:1381-1519]`. The commit cut is the only exclusive part, and the test hook exists: `Pause::CommitGateReleased` = "A commit has made its cut and released the exclusive gate, before it writes the nodes; it holds the head lock and the commit lock." `[VERIFIED: crates/slicefs/src/filesystem.rs:386-408]`. Park A's timed commit there (the commit timer runs on the App clock, `StopSignal::with_clock(fs.clock())` `[VERIFIED: mount.rs:1280]`), advance the manual clock, then run creates, writes, fsync and a commit of B and show they finish while A is parked. Also park A at `Pause::CommitGateWait` with a shared hold on A's gate to show B's gate is a different lock.
**What is still shared below the gate:** `SharedDir.packs` (one pack write at a time per process and store dir), held across the write, the fsync of the file and the directory sync `[VERIFIED: crates/storage/src/shared_dir.rs:330-362]`. So a write of B that fills a pack can wait for one pack write of A; it never waits for A's whole commit. Also process-wide: the `WINDOW` buffer mutex in `chunk-store/src/file.rs:163` and `BIG_OUT` in `storage-engine/src/codecs.rs:28` (short copies). State this in the plan; the test passes structurally because the pause point is outside a pack write.

### Pattern 6: The interim GC guard
- **Timer:** `collect_loop` calls the `ReaderCheck` closure before each round and skips with `gc: this round is skipped: {e}` `[VERIFIED: crates/slicefs/src/collector.rs:294-312]`. Today the mount passes `readers_of(app, store)` `[VERIFIED: mount.rs:922-925, 1309-1311]`. Wrap it: the host closure first returns an error when the registry has more than one root, then calls `refuse_beside_readers`.
- **Request:** `slicefs gc` runs in another process and takes no store lock `[VERIFIED: crates/slicefs/src/gc.rs:1-16, 171-175]`. Add a check after `refuse_beside_readers`: when `ctl::mount_live` and the count of `ctl::mount_records` is more than one, refuse. Check again before each round of `run_rounds` (a join can come while `gc` runs).
- `root delete --gc` and `gc.request` no longer exist (grep finds no caller; a test asserts that no `gc.request` file is written `[VERIFIED: mount.rs:2531-2535]`). The only callers of `collect_with` are `run_rounds` (`collector.rs:149`, used by `slicefs gc`) and `collect_loop` (`collector.rs:312`); `run_collect` is called only by a test (`mount.rs:2367`) `[VERIFIED: grep of collect_with|run_collect|storage_engine::collect over crates/]`. So these two hooks are all.
- The cross-process count: `ctl::mount_records` lists regular files named `mount-<32 hex>.json` and must be read "only while [`mount_live`] is true" `[VERIFIED: crates/slicefs/src/ctl.rs:840-845, 874-894]`. One record per mount entry gives the count. Reuse the same 32-hex id for the new per-mount files (`mount-<id>.lock`, `mount-<id>.end`): their suffix is not `.json`, so `is_record_name` never reads them, and `prepare` removes them with the other stale files.
- **Limit of the guard:** it is host-local. A collector on another machine (or `slicefs gc` there) still runs. The real safety for two roots is the engine protocol (leases, floors, noted hits), which is the same as for two writers on two machines. Phase 61 can reduce the "GC cut" to a proof plus a test; flag this to the owner.
- Count tag/pin mounts as roots for the guard or not: recommend "count every entry" (simple and safe); owner may relax it.

### Pattern 7: Unmount and process end in Phase 60
- `run_mount` returns when its own session ends `[VERIFIED: mount.rs:1639-1703]`. In the host, the main thread must wait until the registry is empty before `Started::stop` of the last root, the lock release and exit.
- `unmount --store` waits up to 30 s (`EXIT_WAIT`) until `mounted.lock` is free and the recorded pid exits `[VERIFIED: crates/slicefs/src/unmount.rs:312, 384, 427-468]`. With a second root mounted, that wait times out. Minimal Phase 60 fix: each mount entry holds `ctl/mount-<id>.lock` (content: canonical mount point; ctl/ is 0700 and `report` reads only `mount-*.json`), and `unmount --store` waits for the lock of its mount point when one exists, else for `mounted.lock` as today.
- `unmount` without `--store` finds daemons by command line (`ps`) `[VERIFIED: unmount.rs:1-21]`. For a joined mount that is the client process, which exits at the end of its mount: correct. For the host's own first mount point while other roots run, the host process does not exit, so this wait times out. Phase 60 interim: document it, or parse `--store` from the daemon command line. Full behavior is MULTI-06 (Phase 61).

### Pattern 8: Lock order with several roots
- The rank checker is per thread: `Head = 0`, `Gate = 1`, `Rename = 2`, `Stripe = 3`, `Cell = 4`, `Short = 5`, `Apply = 6`, `Store = 7`; "One thread never holds both" locks of rank `Rename` `[VERIFIED: crates/chunk-store/src/sync.rs:209-237]`.
- Phase 60 rule: **no thread holds a ranked lock of two roots at the same time.** A FUSE worker serves one session; the commit timer, flusher and renew thread belong to one root; the ctl thread routes one request to one root and drops it before the next; the signal stop and the guard read the registry and take no lock of a root.
- The host registry mutex and the sibling set of the engine are leaf locks: never held across `start()`, a FUSE callback, a commit, a lease call or any I/O. A writer never holds its own `state` while it takes a sibling's `state`.
- Shared lower locks (`SharedDir.packs`, `WINDOW`, `BIG_OUT`) stay leaves below `Store`, as today.
- For Phase 61 (the cut over all roots): take the head locks of all roots in one fixed order (for example by ref ID), then the gates in the same order, and never a gate of root X while a later-ordered head lock is still to be taken. Give the checker a sub-rank (the order index) for same-rank locks of different roots.

### Pattern 9: macOS session end per mount
- On macOS the session stop of patch 5 does not apply: "a stream socket (FUSE-T) never gets the stop" `[CITED: vendor/fuser/PATCHES.md, patch 5]`. A session ends only when its `go-nfsv4` child ends.
- `run_mount` starts one `fuset_watch` per mount; it prints the "mounted" line when the volume appears and reports "no volume" when it never appeared `[VERIFIED: mount.rs:1576-1585, 1620-1624, 1671-1684]`. When its volume is gone it runs `for pid in go_nfsv4_children() { … signal_pid(pid, libc::SIGKILL) }`, and `go_nfsv4_children` is `pgrep -P <this pid> go-nfsv4`: **every** child of the process `[VERIFIED: crates/slicefs/src/fuset_watch.rs:55-66, 102-105]`. With two roots, the unmount of B kills the server of A. Fix: filter the children by the mount point in their command line, as `unmount.rs` already does for `go-nfsv4 … <mountpoint>` lines (`unmount.rs:231-238`).
- The watcher is per session. For a joined mount on macOS, send `Reply::Mounted` after the watcher saw the volume (bounded wait), so the client prints the same "SliceFS mounted at … (backend: fskit, fuse-t: …)" line as today, or the "no volume" error.
- Mount-point form: fuser's macOS mount passes the path as given to `fuse_mount_compat25` `[VERIFIED: vendor/fuser/src/mnt/fuse2.rs:20-35]`; its Linux pure-rust mount canonicalizes it first `[VERIFIED: vendor/fuser/src/mnt/fuse_pure.rs:60-68]`. So canonicalize in SliceFS before `Session::new` on both systems.

### Anti-Patterns to Avoid
- **One shared `Writer` for all roots:** a writer is bound to one branch (`key`, lease in the branch record). Keep one writer per root.
- **Running `start()` on the ctl thread:** a lease wait or a replay would block `root commit` for minutes.
- **Copying sibling index entries into each writer:** memory grows with N × objects; the lookup by reference costs nothing.
- **Trusting a non-canonical mount point on macOS:** FUSE-T drops the volume (see Pitfall 1).
- **Installing signal handlers per root:** `signals::install` is once per process `[VERIFIED: crates/slicefs/src/signals.rs:89-93]`.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Cross-process request channel | a new socket server | the `ctl/` spool (`send`, `serve_once`) | owner check, liveness, schema, tests exist |
| Writer fence per root | a new `roots/<id>.lock` | engine lease + `local/<key>.lock` | one fence on all machines; Phase 33's own lock file was replaced by it |
| Session stop from another thread | ad hoc unmount loops | `fuser::SessionStop` (patch 5) + `unmount::try_soft_unmount` | #606 namespace copies |
| Dedup hit validation | trusting a sibling's word | `Writer::load_pack` | proves the pack is in the store and applies condemn/doom rules |
| GC safety between roots | a new cut protocol in Phase 60 | the guard now; engine protocol | Phase 61 owns the cut |

## Runtime State Inventory

Not a rename phase; the relevant runtime state is the host-local files.

| Category | Items Found | Action Required |
|----------|-------------|------------------|
| Stored data (shared store) | None changes: no new key in `pack/ snap/ branch/ name/ lease/ gc/ sindex/` | none; fixture-v11 check proves it |
| Local files (`ctl/`) | today `server.lock`, `mounted.lock`, `<uuid7>.req/.running/.res`, `mount-<32 hex>.json`; new: `mount-<id>.lock`, `mount-<id>.end` | `prepare` already removes every other file when no live mount holds `mounted.lock` `[VERIFIED: ctl.rs:188-227]`, so stale new files of a crash are cleaned; document them in `store-format.md` "The request spool" |
| Live processes | an older SliceFS mount process may run during an upgrade | a new client sends `Op::Mount`; an old server replies "request … does not parse" `[VERIFIED: ctl.rs:540]`; map it to a clear "older release" message |
| Secrets/env | `SLICEFS_*` env and the config file are read by the host only | a joined mount's env/config differences are ignored or refused (owner decision 4) |
| Build artifacts | none | none |

## Common Pitfalls

### Pitfall 1: Non-canonical mount point on FUSE-T
**What goes wrong:** a volume whose mount point goes through `/tmp` (a symlink to `/private/tmp`) dies 1-2 s after the mount. The FUSE-T log said `FSKit mount disappeared; shutting down helper: /tmp/twofs-22304-5734/a`; the mount table listed `/private/tmp/...`. A mixed run in one process separated path from run order (`a` under `/tmp`, `b` under `/private/tmp`):
```
a reads A: true
b reads B: true
after 3 s: a reads A: false b reads B: true
before server: 38136 38134 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/twofs5-21221/b
umount_and_join b: Ok(())
a reads A after b ended: false
umount_and_join a: Err(Os { code: 54, kind: ConnectionReset, message: "Connection reset by peer" })
left /private/tmp/twofs5-21221/a
```
`[VERIFIED: probe on this host, macOS 26.2, FUSE-T 1.2.9]`
**How to avoid:** canonicalize the mount point in the client and pass the canonical path to `Session::new` (Pattern 9). Today `serve` passes the path as given `[VERIFIED: mount.rs:1711-1718]`; `fuset_watch` canonicalizes only for its watch: "The kernel mount table holds the resolved path (/tmp -> /private/tmp)." `[VERIFIED: crates/slicefs/src/fuset_watch.rs:77-78]`. Whether a single `slicefs mount /tmp/x` fails the same way today was not tested `[ASSUMED]`; if it does, this is a separate bug for an issue.
**Warning signs:** `ECONNRESET` on the mount; the log line above; a mount left in the table after the process exit (`diskutil unmount force` cleans it).

### Pitfall 1b: The unmount watcher kills the FUSE-T servers of all roots (macOS)
See Pattern 9. Without the fix, MULTI-06-like damage happens already in Phase 60 tests: the unmount of B ends A's session with no final commit (A's write log replays at the next mount). The macOS host test must unmount B and then check that A still reads and writes.

### Pitfall 2: Linux mount namespaces
**What goes wrong:** the host mounts in its own mount namespace. A client in another namespace (a container, `unshare -m`) never sees the mount. `run.sh` runs each command in `unshare -m --propagation private` `[VERIFIED: scripts/docker-linux-test/run.sh:4-8 and the RUN array]`, so both mounts of a test must start in one such shell. Not probed with two namespaces `[ASSUMED]`.
**How to avoid:** the client sends `readlink /proc/self/ns/mnt`; the host refuses a different value with a clear message. `run.sh` tests must start both mounts inside the same `unshare` shell.

### Pitfall 3: Lines of a joined start go to the wrong terminal
`start()` prints with `println!`/`eprintln!` (the target line, `Replayed`, compression, tar view, follow lines, expiry notes, set-aside message) `[VERIFIED: mount.rs:1044-1046, 1155, 1243-1247, 1262-1266; mount.rs:231-233]`. In a join these appear on the host's terminal. Route them through a line sink (like `LeaseSetup::sink`) and return them in the reply. Runtime lines (lease lost, collector) stay on the host's stderr; prefix them with the mount point.

### Pitfall 4: One panic aborts every root
`pool::install_abort_hook` aborts the daemon on a panic of a request thread (POOL-03) `[VERIFIED: mount.rs:1626-1629]`. With N roots one panic ends all mounts; each journal replays at the next mount. Accept and document.

### Pitfall 5: Memory is N times per process
Per root: dirty budget, metadata node cache (`--meta-cache-size`, default 64 MiB), the index of places of its writer, upload slots, request pool. Per-file memory stays bounded (no change to file paths); the process total grows with the root count. State it in `limits.md`.

### Pitfall 6: Commit request with no selector
`Op::Commit { sel: None }` means "the mounted branch" `[VERIFIED: ctl.rs:409-413]`. With N writable roots, refuse with "several roots are mounted; give the ref" (a changed CLI behavior: docs).

### Pitfall 7: Existing tests that assert the old refusal
`a_writable_mount_is_fenced_by_its_lease_and_holds_its_mounted_lock_until_stop` asserts that a second mount of another branch is refused with "held by another process" `[VERIFIED: mount.rs:2465-2483]`. `fuse_mount_tests.rs` uses `ONE_MOUNT` because "`run_mount` installs process-wide signal handlers" `[VERIFIED: crates/slicefs-cli/tests/fuse_mount_tests.rs:40-42]`. Plans must rewrite these, not delete them.

### Pitfall 8: Docs checks
`troubleshooting.facts` row F11 points at the `mounted.lock` text at `ctl.rs:295` `[VERIFIED: docs/user/troubleshooting.facts:36]`; `docs/user/troubleshooting.md:76-82` explains "This release mounts a store only one time on one machine". Both change. `commands.md` is generated from `--help` (`docs-check.py commands`); any help text change regenerates it. `limits.md`, `roots.md` ("A second mount of the same store on the same machine is refused" `[VERIFIED: docs/user/roots.md:233]`), `docs/design/limits.md:22,96-102` and `store-format.md:1036-1040` also state the old rule. Each changed page goes through `af:plain` and gets a row in the phase af:plain table (`docs-check.py summary`).

## Code Examples

### Two sessions in one process (probe, verified on this host)
```rust
// Source: scratchpad probe against vendor/fuser (macOS 26.2, FUSE-T 1.2.9, backend=fskit)
let sa = Session::new(Fs { text: "A\n" }, &a, &cfg()).expect("mount a").spawn().expect("spawn a");
let sb = Session::new(Fs { text: "B\n" }, &b, &cfg()).expect("mount b").spawn().expect("spawn b");
// ... both read; then
sb.umount_and_join();   // Ok(()); a keeps serving
sa.umount_and_join();   // Ok(())
```
Output on `/private/tmp` paths:
```
a reads A: true
b reads B: true
after 3 s: a reads A: true b reads B: true
before server: 24361 24360 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/twofs4-4016/a
before server: 24362 24360 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/twofs4-4016/b
umount_and_join b: Ok(())
after b server: 24361 24360 /usr/local/bin/go-nfsv4 -r --backend fskit /private/tmp/twofs4-4016/a
a reads A after b ended: true
umount_and_join a: Ok(())
no twofs mount left
```
The same probe (no `backend=fskit` option) in the `run.sh` image (`slicefs-fusetest`, `--device /dev/fuse --cap-add SYS_ADMIN`, inside `unshare -m --propagation private`, after the 45 s container age):
```
a reads A: true
b reads B: true
after 3 s: a reads A: true b reads B: true
umount_and_join b: Ok(())
a reads A after b ended: true
umount_and_join a: Ok(())
exit=0
```
`[VERIFIED: Linux FUSE probe in Docker/OrbStack, this session]`. On Linux each `Session::new` makes its own mount and its own device fd (`fuse_mount_pure` → `fuse_mount_sys`, else `fusermount`) `[VERIFIED: vendor/fuser/src/mnt/fuse_pure.rs:60-128]`; fuser's only process-wide session state is an ID counter and a thread-local session ID used by `BackgroundSession` `[VERIFIED: vendor/fuser/src/session.rs:60-69]`.

In SliceFS keep the current style per session (`Session::new`, `set_stop`, `run` on its own thread, then `Started::stop`), as `serve` does today.

### Guard in the collector check (shape)
```rust
// Source: pattern of crates/slicefs/src/mount.rs:922-925 (readers_of)
let host = Arc::clone(&host);
let readers = readers_of(app, store);
let check: ReaderCheck = Box::new(move || {
    if host.roots() > 1 {
        return Err(std::io::Error::other("more than one root is mounted; GC waits until one is left (#92)"));
    }
    readers()
});
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| One writer per store (#92 text: "two writers of one active pack, two indexes…") | Many writers, leases, floors, condemn/doom (`storage-many-writers.md`) | before v2.8 `[ASSUMED: exact release]` | The #92 risks of option (b) are mostly gone; option (a) is still the owner's choice and gives shared dedup and one collector |
| Per-root lock file `roots/<id>.lock` (Phase 33, STATE decision 33-01) | Engine lease in the branch record + journal flock (no `roots/` lock in the code now: grep finds none) | after v2.4 `[ASSUMED: exact release]` | No new lock file is needed for MULTI-05 |
| `gc.request` online GC files | Engine collector thread + `slicefs gc` beside mounts | after Phase 35 `[ASSUMED: exact phase]` | The guard has two hooks only |

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A2 | A single `slicefs mount /tmp/x` on macOS has the same FUSE-T symlink problem as the probe | Pitfall 1 | Only the docs/pitfall wording; canonicalizing is right either way |
| A3 | The sibling lookup can find "upload finished" packs from a writer's own state without new locks beyond its `state` | Pattern 4 | The planner must read `Core::upload`/`own` before the task; a pack still in flight must give no answer |
| A4 | Interim behavior of `unmount` (no `--store`) for the host's own mount point is acceptable to document until Phase 61 | Pattern 7 | If not, Phase 60 must parse `--store` from the daemon command line |
| A5 | One collector thread per host (interval of the first writable root) is acceptable | Pattern 6 | Else keep one per root; the guard makes them skip anyway |
| A6 | Two mount namespaces: the join check by `/proc/self/ns/mnt` is enough | Pitfall 2 | A container client could see no mount; test in Docker with two `unshare` shells |
| A7 | The release or phase in which the old approaches of "State of the Art" changed | State of the Art | None for the plan |

## Open Questions (owner: one-way doors) — all RESOLVED 2026-12-20 by D1-D4 of 60-CONTEXT.md

1. **Public CLI contract of a joined `mount`.** Recommended: it stays in the foreground as a proxy of its own mount (lines, exit code, signal unmounts only its mount point), so scripts with `wait $MP`, systemd units and containers keep working. Alternative: it returns at once. Also: the first `mount` process now lives until the last mount of the store ends. **RESOLVED by D1 (60-CONTEXT.md): the joined `mount` stays in the foreground; the first mount process is the store process.**
2. **Process model.** Recommended H1: the first `mount` process is the host. Alternative H2: the first `mount` spawns a separate host process and every `mount` is a client (symmetric semantics, but a hidden subcommand, log routing, and impact on a program that embeds SliceFS). **RESOLVED by D1: H1, the first `mount` process is the host.**
3. **Control protocol.** Recommended: `Op::Mount` under the spool with `SCHEMA` 1 (an old server answers "does not parse", which the client maps to "the running mount of S is an older release; unmount it first"), or bump to schema 2. New local files `ctl/mount-<id>.lock` and `ctl/mount-<id>.end` (local, not the shared store; document in `store-format.md`). **RESOLVED by D2: `Op::Mount` under schema 1, the older-release text, local files `ctl/mount-<id>.lock` and `ctl/mount-<id>.end`.**
4. **Which flags are per root and which are fixed by the host.** Recommended per root: mount point, `--root/--branch/--commit/--temp/--tar`, `--noatime`, `--allow-other`, `--wal-strategy`, `--commit-interval`, dirty values, `--meta-cache-size`, `--workers`, `--zstd`. Fixed by the host (a different value is refused, or a note): `--local-dir`/`local_dir`, `machine_id_file`, `pools`, `--backend`, `--gc-interval`, the config file and env. For an S3 store the `ctl/` folder is inside `--local-dir` `[VERIFIED: crates/slicefs/src/app.rs:204-209]`, so two different local dirs never meet. **RESOLVED by D3: D3 replaced the per-root split recommended here. Per root are only the ref selection, `--read-only` and the mount point; every other option is of the whole store, and a joined mount that gives a different value is refused (plan 60-03, PD-11).**
5. **MULTI-05 text.** A new message that names the mount point (recommended), or reuse `busy_text`. **RESOLVED by D4(d): a new message that names the mount point.**
6. **`root commit <store>` with no ref and several roots:** refuse (recommended) or commit all. **RESOLVED by D4(a): refuse and ask for the ref.**
7. **Guard scope:** count tag/pin mounts or only writable roots. **RESOLVED by D4(b): tag and pin mounts count (and read-only mounts, also alone: B1 of the plan check).**
8. **"Stored once" scope:** recommended "after A's data is durable (fsync or commit), B's write is a dedup hit"; data still in A's RAM pack may be stored twice and is merged by a later GC. **RESOLVED by D4(c): after A's data is durable.**

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Rust toolchain | build, tests | yes (`~/.cargo/bin/cargo`, not on PATH) | cargo 1.95.0-nightly | — |
| FUSE-T | macOS FSKit test | yes | `/usr/local/lib/libfuse-t-1.2.9.dylib` (and 1.0.54) | — |
| macOS | FSKit | yes | 26.2 | — |
| Docker (OrbStack) | Linux FUSE tests via `run.sh` | yes | server 29.8.2, context orbstack | — |
| python3 | `docs-check.py` | yes | 3.9.6 | — |
| cargo-nextest | `nextest.toml` in run.sh image | not on host | — | plain `cargo test` |

Missing with no fallback: none.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust built-in test harness (`cargo test`); shell scripts for real mounts |
| Config file | `scripts/docker-linux-test/nextest.toml` (Docker), none on host |
| Quick run command | `~/.cargo/bin/cargo test -p slicefs --lib -- store_host:: ctl:: collector:: gc::` (and `~/.cargo/bin/cargo test -p storage-engine --features conformance -- sibling` for the sibling lookup; package names `slicefs`, `storage-engine`, `slicefs-cli` from their `Cargo.toml`) |
| Full suite command | `scripts/docker-linux-test/run.sh all` (workspace tests + smoke scripts + fixture-v11 + quick-start), `scripts/docker-linux-test/run.sh pjdfstest`, host: `cargo test --workspace` |

### Phase Requirements → Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| MULTI-01 | two roots in one host, each reads back its own content (in-process, no FUSE, ManualClock) | unit | `cargo test -p slicefs --lib -- store_host::tests::two_roots` | ❌ Wave 0 |
| MULTI-01 | `slicefs mount` B joins the running A; writes in both; content checks; unmount both | integration (Linux) | `scripts/docker-linux-test/run.sh multi-mount` (new mode, script `multi-mount.sh`, both mounts in one `unshare` shell) | ❌ Wave 0 |
| MULTI-01 | same on FSKit, canonical `/private/tmp` names, fresh names, short timeouts | manual/host script | `scripts/macos-mount-test/multi-mount.sh target/debug/slicefs` | ❌ Wave 0 |
| MULTI-01 | stored once: A writes + fsync, B writes same bytes → B's puts are hits; pack bytes do not grow | unit + engine conformance | `cargo test -p storage-engine --features conformance -- sibling` ; `cargo test -p slicefs --lib -- store_host::tests::stored_once` | ❌ Wave 0 |
| MULTI-02 | A parked at `Pause::CommitGateReleased` (manual clock fires A's timer); B create/write/fsync/commit finish | unit | `cargo test -p slicefs --lib -- store_host::tests::commit_of_a_does_not_stop_b` | ❌ Wave 0 |
| MULTI-05 | second writable add of the same root → clear message; `--force-takeover` refused; tag mount beside two writable roots reads | unit + Linux script | `cargo test -p slicefs --lib -- store_host::tests::second_writable_refused` | ❌ Wave 0 |
| guard | collector thread skips with 2 roots (manual clock, sink lines); `gc_report` refused with 2 roots, runs with 1 | unit | `cargo test -p slicefs --lib -- store_host::tests::no_gc_with_two_roots` | ❌ Wave 0 |
| join protocol | `Op::Mount` round trip; host-race (two hosts → one joins); stale ctl files of a crashed host cleaned; old-server "does not parse" mapping; namespace mismatch refused (Linux) | unit (spool, real `POLL`, bounded) | `cargo test -p slicefs --lib -- ctl::tests` and `cargo test -p slicefs-cli --test ctl_spool_tests` | partly (ctl tests exist) |
| gate | single-root mount unchanged; format-11 fixture; pjdfstest | regression | `run.sh test`, `run.sh fixture-v11`, `run.sh pjdfstest` | ✅ |
| docs | commands.md = `--help`; troubleshooting facts; guide index; af:plain table | CI check | `python3 -I scripts/docs-check.py commands target/debug/slicefs`; `... facts docs/user/troubleshooting.facts docs/user/troubleshooting.md`; `... index`; `... summary <SUMMARY>` | ✅ |

### Sampling Rate
- **Per task commit:** the quick run command for the touched module.
- **Per wave merge:** `run.sh test` (Linux) and `cargo test --workspace` on the host.
- **Phase gate:** `run.sh all`, `run.sh pjdfstest`, `run.sh multi-mount`, the macOS host script, and the docs checks, all green before `/gsd-verify-work`.

### Wave 0 Gaps
- [ ] `crates/slicefs/src/store_host.rs` tests module (two roots on a `ManualClock` App; uses `start` + `fuser::Filesystem::destroy` + `stop` as `mount.rs` tests do).
- [ ] engine conformance test for the sibling lookup (durable pack hit; RAM pack no hit; B's commit names A's pack; A dies → pack kept, A21).
- [ ] `scripts/docker-linux-test/multi-mount.sh` and the `multi-mount` mode in `run.sh` (also add it to `smoke` and `all`).
- [ ] `scripts/macos-mount-test/multi-mount.sh` (canonical paths under `/private/tmp`, timeouts on every wait).
- [ ] Rewrite `a_writable_mount_is_fenced_by_its_lease_and_holds_its_mounted_lock_until_stop` and the `ONE_MOUNT` note.
- [ ] `fuset_watch` unit test: with two fake mount points, the watcher of one ends only the `go-nfsv4` child whose command line names its mount point (parse with the `unmount.rs` helper).

Virtual time: the in-process tests use the App `ManualClock` (`AppBuilder::clock`) for the commit timer, collector and lease; only the spool and real-mount tests use real time (real processes are the point), each wait with a bound.

## Security Domain

`security_enforcement` is not set in `.planning/config.json`, so it is on.

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | — |
| V3 Session Management | no | — |
| V4 Access Control | yes | `ctl/` mode 0700, owner = euid (`check_owner`); host refuses a request file whose uid is not its euid; mounts run as the host user |
| V5 Input Validation | yes | serde-typed `Op::Mount`, `MAX_BODY`, absolute canonical mount point, no NUL, option ranges checked as on the command line (`DirtyConfig::check`, workers ≥ 1) |
| V6 Cryptography | no | — |
| V12 Files and Resources | yes | `O_NOFOLLOW`, `create_new` for replies (existing), same for `mount-<id>.lock/.end` |

### Known Threat Patterns
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Another local user asks the host to mount over a path | Elevation of privilege | 0700 `ctl/` + owner check + uid check of the request file |
| Symlink in `ctl/` redirects a lock or reply | Tampering | `O_NOFOLLOW`, `symlink_metadata` checks (existing code) |
| Flood of mount requests | Denial of service | one mount thread per accepted request; a cap on entries (for example 64) |
| Client in another mount namespace | Spoofing (mount appears elsewhere) | mnt-ns id check |
| Mount point path leaks into a public bug report | Information disclosure | `report` reads only `mount-*.json` (no paths); keep paths only in `mount-<id>.lock` |

## Sources

### Primary (HIGH confidence)
- Code read this session: `crates/slicefs/src/{mount.rs, ctl.rs, app.rs, open.rs, collector.rs, gc.rs, header.rs, lease.rs, signals.rs, unmount.rs, commit_timer.rs, filesystem.rs}`, `crates/storage-engine/src/{writer.rs, store.rs, branch_log.rs, dedup.rs}`, `crates/storage/src/shared_dir.rs`, `crates/chunk-store/src/{engine.rs, sync.rs}`, `vendor/fuser/{build.rs, PATCHES.md, src/session.rs, src/mnt/fuse2.rs}`.
- `docs/design/storage-many-writers.md` (Collect, Why this is safe, attacks A21, A local directory).
- `docs/design/store-format.md` (The request spool), `docs/design/limits.md`, `docs/user/{limits,roots,troubleshooting}.md`, `docs/user/troubleshooting.facts`.
- `gh issue view 87`, `gh issue view 92` (with comments).
- FSKit probe on this host (output pasted above; FUSE-T log `~/Library/Logs/fuse-t/fuse-t.log`).

### Secondary / Tertiary
- Web search for FUSE-T multi-mount behavior found nothing authoritative; the probe replaces it.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH (no new crate; versions read from files)
- Architecture: MEDIUM (code facts verified; the design needs owner choices on the one-way doors)
- Pitfalls: HIGH for 1 (probe), 3, 6, 7, 8 (code); MEDIUM for 2 (namespace behavior from run.sh notes, not run)

**Research date:** 2026-12-19
**Valid until:** 2027-01-18 (code moves fast; recheck `ctl.rs` and `writer.rs` line numbers before planning)
