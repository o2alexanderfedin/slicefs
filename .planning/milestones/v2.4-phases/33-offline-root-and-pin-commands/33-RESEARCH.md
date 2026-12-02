# Phase 33: Offline root and pin commands - Research

**Researched:** 2026-11-30
**Domain:** Rust CLI over the SliceFS ref registry (`metadata` crate) and the store/root locks (`slicefs-cli` crate). No web research: the roadmap marks this phase "standard patterns", so every finding below comes from reading the repo this session.
**Confidence:** HIGH for the code facts and the lock/read answers. MEDIUM for the three design recommendations that change record layouts (default as a property, high-water in the checkpoint, expiry as a property); they are reversible and listed in the Assumptions Log and Open Questions.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

#### Carried from Phases 31-32 (not reopened)
- Refs are registry entries (UUIDv7 ID, kind branch/tag/pin/temp, target commit, creation time, optional parent, properties). Pins target commits only (D3).
- `put_ref` / `del_ref` are the only registry writers; they refuse the owner ref, the default ref (delete), non-commits, and raw-hash targets during a GC (`GcRunning`, `GcChangedDuringVerify`, `TargetUnresolved`). Each error names the ref.
- Caps: `MAX_REFS` 16,384, `MAX_CHECKPOINT_BYTES` 32 MiB; soft limit 10,000 refs (docs/user/limits.md).
- Per-root flock now (D11). No store backward compatibility; record layouts may change (still format 9 unless a layout must change).
- Expiry: explicit synced removal record, one `now` per pass, never while the clock is behind the highest time the registry has seen (D5). Temp-branch TTL default 24 h (D4; creation is Phase 34).
- Selectors: full ID, unique prefix of at least 6 hex digits, unique `name`; display the shortest unique prefix (D16).

#### Decided autonomously (reversible)
- [Offline scope] Q: "How does a command know the store is not mounted?" -> Selected: "mutating commands (`root create|set|unset|clone|delete`, `pin add|rm`) take the existing exclusive offline store lock that `gc`/`scrub` use; if a mount holds the store they fail with a clear message that live changes come with `ctl/` (Phase 35). Read-only commands (`root list`, `root log`, `pin list`) also run while a mount holds the store if research shows the committed segments can be read safely then (as `stats` does); else they refuse the same way" - research must confirm.
- [MNT-02] Q: "Per-root lock?" -> Selected: "`roots/<id>.lock` flock; a mount takes the lock of the ref it mounts (today the default branch) for its whole life; `root delete` and the expiry pass try the lock first and refuse (delete) or skip (expiry) a held ref; `root list` shows `mounted` from a non-blocking try of the lock; `mount.lock` is never consulted for this" - D11. A stale lock file without a holder is not "mounted".
- [Empty commit] Q: "What does `root create` point at?" -> Selected: "a commit of an empty tree (the empty root of the five maps), no parent; written once and reused (content-addressed)" - research OQ4 of Phase 31.
- [Default branch] Q: "How is the default chosen or changed?" -> Selected: "a registry property of one branch; `root set <store> <ref> default` (no value) moves it to that branch (branches only); `root delete --force` of the default leaves the store with no default, and a later mount without a ref fails with a message that names `root set ... default`" - cheap to change.
- [Delete] Q: "Last branch?" -> Selected: "refuse deleting the default branch or the last branch without `--force`; print the last commit hash; never free objects (the next GC does); `--gc` runs an offline GC after the delete" - ROOT-05.
- [Clone] Q: "Shape?" -> Selected: "`root clone <store> <source> [--name N] [--kind branch|tag]` (default branch); new ref at the source's target commit, `parent` = that commit; O(1), no object copy; source may be any ref kind" - ROOT-04. A clone of a ref with a write log left by a crash takes its last committed state (replay is Phase 34).
- [Log] Q: "Which parent does `root log` follow?" -> Selected: "the first parent only; one line per commit (short hash, time, node, message); stop at the first parent that is not in the store and print it as `(pruned)`; bounded memory (no visited set needed: a chain)" - ROOT-07, CMT-03.
- [List] Q: "Default kinds in `root list`?" -> Selected: "all kinds; `--kind K` filters; `--json` gives full IDs, full commit hashes and a `schema` version field; human output shows the shortest unique ID prefix (at least 6 hex digits)" - ROOT-02.
- [Set/unset] Q: "Reserved keys?" -> Selected: "`name` (validated by REG-04 rules) and `default` (see above) are special; other keys are free UTF-8 within the registry property limits; a property change writes a `RefPut` with the same target, so no commit hash changes" - ROOT-03.
- [Pins] Q: "`pin add` target?" -> Selected: "a full commit hash only (object hashes never take prefixes), or `--ref <selector>` to pin a ref's current commit; `--ttl` sets an expiry; `pin list` shows pins only; `pin rm <selector>`" - PIN-01. A raw hash goes through protocol C (offline: no GC runs, so the closure check decides).
- [TTL format] Q: "How is a TTL written?" -> Selected: "a number with a unit `s|m|h|d|w` (for example `30m`, `24h`, `7d`), hand-parsed, no new crate; stored as an absolute expiry time (Unix seconds) in the ref" - cheap to change.
- [Expiry pass] Q: "When does expiry run?" -> Selected: "at the start of every mutating offline root/pin command, of offline `gc`, and at mount start (after replay); one `now` per pass; skip the pass (with a note on stderr) when `now` is lower than the registry high-water time; each removal is its own synced `RefDel`" - PIN-02 with an injected clock in tests.
- [High-water time] Q: "Where is the highest time stored?" -> Selected: "a registry field updated by every registry change (max of record times), carried in the checkpoint" - layout change allowed (no compat).

### Claude's Discretion
- Exact CLI help text, column layout, JSON field names (beyond `schema`).
- Where the selector and TTL parsers live (registry module vs CLI).

### Deferred Ideas (OUT OF SCOPE)
- Pins on file manifests or subtrees (FUT-01, FUT-02).
- Live (mounted) registry changes (Phase 35).
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| ROOT-01 | `root create` makes a branch at an empty commit, prints its ID | Finding 4 (empty commit built as `seed` does), Finding 3 (offline open + `put_ref`) |
| ROOT-02 | `root list [--kind] [--json]` with shortest prefix, kind, name, target, parent, time, expiry, mounted | Findings 1, 2, 5, 7 |
| ROOT-03 | `root set|unset` properties; no commit hash changes | Finding 3 (`put_ref` with the same target), Finding 5 (default and `expires` as properties) |
| ROOT-04 | `root clone` O(1) | Finding 3 (target is "named", so no closure walk), Finding 5 |
| ROOT-05 | `root delete [--force] [--gc]` | Findings 2, 3, 6; Open Questions 1 and 3 |
| ROOT-07 | `root log` | Finding 8 |
| REG-04 | names, full ID, >=6-hex prefix, unique name, "ambiguous" | Finding 5 |
| PIN-01 | `pin add|list|rm` keep a commit alive | Findings 3, 5, 9 |
| PIN-02 | explicit synced expiry, one `now`, high-water guard, mounted never expires | Finding 6 |
| MNT-02 | per-root flock, "mounted" from the flock only | Finding 2 |
</phase_requirements>

## Summary

Every piece Phase 33 needs already exists below the CLI layer. `put_ref` and `del_ref` make a registry change durable on their own (a `RefPut`/`RefDel` record, synced, `log_durable`), so an offline command needs no commit to be safe. The non-FUSE open path is the one `mount::load_store_with` already runs (steps 4-6) and the one `start()` runs in-process in tests, but it must not be reused as is: it takes `mount.lock` and removes a stale one. Read-only commands can read a mounted store the way `stats` and `scrub` do (replay the committed segments, open the chunk store read-only); the only race is a segment file removed between the directory listing and the open, which gives an error, not wrong data, and a short retry fixes it.

Four things in the locked decisions do not fit the code as it is and need a planner decision (all in Open Questions): (1) the default ref lives only in the checkpoint, so "move the default" has no durable record unless the default becomes a property; (2) `del_ref` refuses the owner and the default ref and `check_head` refuses a store whose owner ref is gone, so `root delete --force` of the default cannot work as the decisions describe; (3) "high-water time carried in the checkpoint" needs a place for the time between two checkpoints (`RefPut` has only `created_at`, `RefDel` is exactly 16 bytes); (4) "empty commit written once and reused" is not true as built, because the root inode and the commit carry the current time.

One trap decides the shape of every mutating command: a commit installs a new root segment and then deletes every older segment, including the write-log records of a crashed mount that nobody has replayed (replay is Phase 34). So an offline command must call `commit()` only when the scanned write log is empty, and otherwise leave its synced `RefPut`/`RefDel` records as they are.

**Primary recommendation:** add one new module `crates/slicefs-cli/src/roots.rs` (offline open, `RootLock`, registry read with retry, command bodies, expiry pass), put the pure logic (name rules, selector resolution, shortest prefix, TTL parse, high-water, default/expires helpers) in `metadata::registry`, wire `Cmd::Root` and `Cmd::Pin` as nested clap subcommands, and take `roots/<id>.lock` in `mount::start` right after the load.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Name rules, selector resolution, shortest prefix, TTL parse | `metadata::registry` (pure) | CLI (calls it) | No I/O; unit-testable; one rule set for CLI now and `ctl/` later |
| Durable ref change | `metadata::store` (`put_ref`/`del_ref`) | WAL (`log_durable`) | Locked: the only registry writers |
| Store exclusion for writers | `slicefs-cli::header` (`lock_offline`) | `roots.rs` | Existing exclusive flock on the store directory |
| "Mounted" per ref | `slicefs-cli::roots::RootLock` (flock on `roots/<id>.lock`) | `mount::start` takes it | MNT-02: never `mount.lock` |
| Read-only listing | CLI reads committed segments (`scan_store`) | read-only chunk store for `root log` | Same as `stats`/`scrub` |
| Expiry pass | `roots.rs` (function taking `now: u64`) | called by offline commands, offline `gc`, `mount::start` | One implementation, one `now`, injectable |
| Empty commit | scratch `DictMetadataStore` on the same `StoreIo` | `seed.rs` is the model | Reuses the commit code; no new tree writer |

## Standard Stack

### Core
| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| clap (derive) | workspace `4` | nested `root` and `pin` subcommands | already the CLI parser [CITED: Cargo.toml `clap = { version = "4", features = ["derive"] }`] |
| serde + serde_json | workspace `1` | `root list --json` | already used by `stats`/`scrub` [CITED: crates/slicefs-cli/Cargo.toml dependencies] |
| thiserror | workspace `2` | error enums for selector/TTL/name errors | already used [CITED: crates/slicefs-cli/Cargo.toml] |
| std `File::try_lock` / `try_lock_shared` | std | per-root flock | already used for the store lock [CITED: crates/slicefs-cli/src/header.rs:759-771 `dir.try_lock()`, `dir.try_lock_shared()`] |

No new crate. TTL parsing, UTC time formatting, UUID hex parsing and the shortest-prefix scan are small hand-written functions (locked: "hand-parsed, no new crate").

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| Hand-written UTC date text | `chrono`/`time` | New dependency for one column. Print Unix seconds in `--json` and `YYYY-MM-DDTHH:MM:SSZ` (about 12 lines, civil-from-days) in text. |
| NFC normalization of names (D16) | `unicode-normalization` | REG-04 does not list it; skip (no new crate). |

**Installation:** none.

## Package Legitimacy Audit

This phase installs no external package. Audit not applicable.

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Architecture Patterns

### System Architecture Diagram

```
slicefs root|pin <cmd> <store> ...
        |
        v
  clap (cli.rs: Cmd::Root{RootCmd} / Cmd::Pin{PinCmd}); --json is the existing global flag
        |
        +-- read-only: list | log | pin list ---------------------------------------+
        |     header::check(Want::Read)                                              |
        |     roots::read_registry(store)  = scan_store, retry x3 on NotFound/"changed"
        |     (log only) content::open_read_only -> NodeReader -> read_commit chain  |
        |     RootLock::is_held(store,id) per row  (open existing file, try_lock)    |
        |     print text or JSON                                                      |
        |                                                                             |
        +-- mutating: create|set|unset|clone|delete|pin add|pin rm ------------------+
              header::check(Want::Write)
              header::lock_offline(store)        <- fails "in use" while a mount holds it
              scan_store -> {head, registry, log}   (decide everything first, no write yet)
              resolve selector / validate name / parse TTL / check default+last-branch
              open writable: store_io + load_from_root + check_head + attach_refs(owner=head.owner)
                              + create_wal(NoWal, next segment id)
              expiry pass (now once): skip if now < registry.high_water; RootLock::try per candidate
              put_ref / del_ref   -> RefPut/RefDel record, synced (durable here)
              if state.log.is_empty(): meta.commit()   (folds registry + high-water into a RootUpdate,
                                                         drops older segments)
              meta.shutdown_wal(); cs.close()
              print result (ID, last commit hash, ...)

mount::start (writable)
   load_store_with -> RootLock::try_acquire(owner id, exclusive) -> replay_log+commit -> expiry pass(now)
   ... Started.stop(): drop fs, mount.lock, root lock, store lock (in that order)
```

### Recommended Project Structure
```
crates/metadata/src/registry.rs      # + validate_name, resolve(), short_prefixes(), parse_ttl(),
                                     #   high_water, default/expires helpers, RefId::from_hex_prefix
crates/metadata/src/store.rs         # + note_time()/high_water()/owner() accessors, high-water in finish_commit
crates/slicefs-cli/src/roots.rs      # NEW: RootLock, read_registry, open_offline, commands, expiry pass
crates/slicefs-cli/src/cli.rs        # + Cmd::Root{RootCmd}, Cmd::Pin{PinCmd}, parse tests
crates/slicefs-cli/src/main.rs       # + two match arms (same error pattern as the others)
crates/slicefs-cli/src/mount.rs      # root lock + expiry pass in start(); check_head -> pub(crate)
crates/slicefs-cli/src/gc.rs         # expiry pass before the roots in gc_report (only when due)
crates/slicefs-cli/src/seed.rs       # default as property (if Open Question 4 is accepted)
crates/slicefs-cli/tests/root_commands_tests.rs   # NEW: binary tests, no FUSE
crates/slicefs-cli/tests/pin_expiry_tests.rs      # NEW: pin/expiry/MNT-02 tests, lib-level + binary
```

### Findings (the ten questions)

**Finding 1 - Store locking and read-only reads (Q1).**

Today's locks, all verified by reading:
- The offline store lock is an exclusive `flock` on the store directory: `pub fn lock_offline(store: &Path) -> std::io::Result<StoreLock>` [VERIFIED: crates/slicefs-cli/src/header.rs:793], built on `try_store_lock` (opens the directory, `try_lock`, retries up to `LOCK_RETRY` = 250 ms) [VERIFIED: header.rs:759-771]. Offline `gc` takes it at `let _store_lock = crate::header::lock_offline(store_path)?;` [VERIFIED: gc.rs:182]; `seed` and `rehash` take it too (seed.rs:77, rehash.rs:153). A writable mount holds the same lock exclusive for its whole life (`lock_write_mount`, header.rs:803; mount.rs:113). A read-only mount holds it shared (`lock_read_mount`, header.rs:785).
- `mount.lock` is a separate RAII file made by `acquire_mount_lock`; a crash leaves it behind, and `load_store` removes a stale one (mount.rs:117-131) [CITED: crates/metadata/src/mount_lock.rs, crates/slicefs-cli/src/mount.rs:117-131]. `gc_report` still tests `store_path.join("mount.lock").exists()` first and, if present, asks the mount to run the GC [VERIFIED: gc.rs:174]. The new commands must not do this: use only `lock_offline`.
- `locks.rs` is unrelated (namespace stripe locks of the file system core) [CITED: crates/slicefs-cli/src/locks.rs:1-15].

**Recommendation:**
- Mutating commands: `header::check(store, Want::Write)`, then `header::lock_offline(store)` held to the end. Map its "in use" error to a root-specific message ("the store is mounted or another command runs; live changes come with `ctl/` in a later release"). Take the lock before reading the registry, so the read cannot race a writer.
- Read-only commands (`root list`, `root log`, `pin list`): take **no store lock**, exactly as `stats` and `scrub`. Evidence: `stats` runs while mounted ("Works on both mounted and unmounted stores (read-only scan)" and it prints a note when `mount.lock` exists) [VERIFIED: stats.rs:204-211], reads with `load_store_from_segments` and `store_io_read_only` [VERIFIED: stats.rs:253-262]; `scrub` opens the chunk store with `open_read_only`, documented as "the open writes nothing, also while a mount writes to the store" [VERIFIED: content.rs:370-376], and scans segments with `scan_store` [VERIFIED: scrub.rs:398].
- The race: `scan_store` lists `segment-*.seg` files first (`segment_paths`, segment/mod.rs, `std::fs::read_dir` + sort) and opens each one later (`SegmentReader::open`, `File::open`) [VERIFIED: crates/metadata/src/segment/mod.rs `segment_paths`; reader.rs:27]. A commit writes and syncs the new root segment, syncs the directory, and only then deletes the older segments (`rotate_segment`: `writer.sync()`, `sync_all()`, `remove_segments_before(dir, new_id)`) [VERIFIED: crates/metadata/src/wal/mod.rs:414-437]. So a reader either lists the new root segment (consistent) or lists only old segments that may vanish before the open: `File::open` fails with `NotFound`, `SegmentError::Io`. It never reads a wrong registry. A torn record at the tail of the active segment is read as the end of the log [CITED: segment/mod.rs pass-1 comments, "a torn record" handling at the `WriteLogRecords` end]. Recommended helper: `read_registry(store)` retries `scan_store` up to 3 times, 50 ms apart, when the error is `SegmentError::Io` with kind `NotFound` or `InvalidData`; any other error is final.
- What a reader sees on a mounted store: the last committed registry plus every synced `RefPut`/`RefDel` after it (`scan_store` applies them on top of the checkpoint) [VERIFIED: segment/mod.rs, `SegmentEntry::RefPut(bytes) => registry.apply_put(e)` and `RefDel => registry.apply_del`]. Print one stderr note when `mount.lock` exists or the store lock is held, as `stats` does.
- `root list` needs no chunk store at all. `root log` opens `content::open_read_only(store)` after the scan (the doc of `store_io_read_only` says load the root from the segments first, then open the store) [VERIFIED: content.rs:362-365].

**Finding 2 - MNT-02, the per-root lock (Q2).**

- Where the mount knows its ref: `load_store_with` has `head.owner` from the scan and passes it to `attach_refs(RefsInit { owner: head.owner, ... })` [VERIFIED: mount.rs:156]. Today the owner is the default branch seed made [VERIFIED: seed.rs:112,147-150]. `DictMetadataStore` keeps the owner in private `RefState.owner`, so add a one-line getter (`owner()`), or return it from the loader.
- Take the lock in `mount::start`, in the `ReadWrite` and `ReadOnly` arms, right after the load and before `replay_log` [VERIFIED: the arm structure at mount.rs:524-540]. No owner (`RefId::NIL`) means no lock. A writable mount takes it exclusive; a read-only mount takes it shared (so two read-only mounts still work, and an exclusive try by `root list` still fails).
- Lifetime: store it in `Started` (`root_lock: Option<RootLock>`), and drop it in `Started::stop` after `drop(fs)` and `mount.lock`, before the store lock [VERIFIED: stop order at mount.rs:640-676, "mount.lock and the store lock go last"]. A crash or `kill -9` releases a flock with the process, so there is no stale "held" state; a leftover `roots/<id>.lock` file with no holder is not mounted (locked decision).
- Path and API: `<store>/roots/<uuid-with-hyphens>.lock` (`RefId` Display gives that form) [VERIFIED: registry.rs:76-89 impl Display for RefId]. `RootLock::try_acquire(store, id, shared) -> io::Result<Option<RootLock>>` creates `roots/` and the file; `RootLock::is_held(store, id) -> bool` opens the file **without creating it** (absent file means not mounted), `try_lock()` exclusive, and drops it at once. A read-only open is enough: `flock` does not need write access. `ErrorKind::Unsupported` means no flock on this file system: treat as not held (the store lock code does the same, header.rs:773-781). Apply the same 250 ms `LOCK_RETRY` loop in `try_acquire` and in delete/expiry checks (a child process that another thread spawns holds a copy of the fd for a moment; header.rs:748-758 documents this on macOS). For `root list`, one try without the retry is enough, but a false "mounted" costs only a label.
- `mount.lock` is never read for this. A test writes a bare `mount.lock` file and checks `mounted: false`.
- `root delete` and the expiry pass, order: store lock first, then `RootLock::try_acquire` of the target (exclusive). Behind the store lock the root lock is always free in this phase (a mount holds both), so the tests must hold `roots/<id>.lock` **directly from the test process** (`RootLock::try_acquire` in the test, store lock not held) and run the binary: `root list --json` shows `"mounted": true`, `root delete` refuses, the expiry pass skips. For the real mount path, `mount::start(&store, &StartArgs { .. Default::default() }, None)` runs without FUSE in the test process [VERIFIED: used this way in crates/slicefs-cli/tests/chunk_profile_tests.rs:232-269], so a test can start a mount, run `root list --json` as a child process (a read-only command does not need the store lock), and see `mounted: true`; then `Started::stop()` and see `false`.
- After a successful delete, remove `roots/<id>.lock` while holding it (best effort).
- Phase 34 reuses `RootLock`; it does not redefine it (ROADMAP note, REQUIREMENTS MNT-02).

**Finding 3 - Offline load and durable ref changes without FUSE (Q3).**

- `put_ref` and `del_ref` need: a write log attached (`NoWriteLog` otherwise) and an attached registry (`NotAttached`) [VERIFIED: store.rs:1657-1664, `log_registry_change`]. The record is written with `w.log_durable(record)`, which is `append`, `write_out`, `flush_and_sync` [VERIFIED: wal/mod.rs:121-127]. So when `put_ref` returns `Ok`, the record is on disk and a replay applies it. No commit is needed for durability: the segment code says "A ref change between commits. It is synced on its own, so it applies whatever the write log's link says" [VERIFIED: segment/mod.rs, comment above `SegmentEntry::RefPut(bytes)` in `scan_store`].
- The non-FUSE open path exists but must be split. `mount::load_store_with` does: header check, `lock_write_mount`, **`acquire_mount_lock` (and removes a stale `mount.lock`)**, `scan_store`, `select_hash`, `store_io`, `load_from_root`, `check_head`, `attach_refs`, `create_wal`, directory sync, `set_wal` [VERIFIED: mount.rs:84-170]. The test helper `load_attached` is the same minus locks and WAL [VERIFIED: crates/slicefs-cli/tests/common/mod.rs, `load_attached`]. Do not call `load_store` from the new commands (it would create and remove `mount.lock`, and a crash would leave one that makes `gc` think the store is mounted). Factor steps `scan_store` ... `set_wal` into one `pub(crate)` function that takes an already-held `&StoreLock`, call it from `load_store_with` (after its two locks) and from `roots::open_offline`. `check_head` is private today (mount.rs:233); make it `pub(crate)`.
- WAL choice: `WalConfig::NoWal` ("No request log: request (`Op`) records are dropped ... Roots and ref records are still written and synced") [VERIFIED: wal/mod.rs:85-88]. An offline command logs no requests.
- **Commit trap.** Every commit calls `install_root` -> `write_root_segment`/`rotate_segment`, which syncs the new root segment and then `remove_segments_before(dir, new_id)`: it deletes **every** older segment [VERIFIED: wal/mod.rs:395-406 and 414-437]. An unchanged-tree commit still does this ("the root record is still installed, so the log generation closes and the older segments go") [VERIFIED: store.rs:1389-1392 comment]. A crashed mount's un-replayed `Op` records sit in those older segments. So: `if state.log.is_empty() { meta.commit()? }`, else do not commit. `state.log` is `StoreState.log: WriteLog` with `is_empty()` [VERIFIED: segment/mod.rs, `pub log: WriteLog` and `WriteLog::is_empty`]. With an empty log the commit is wanted: it writes one `RootUpdate` with the whole checkpoint (registry and high-water), removes the tiny per-command segments, and keeps the owner (the loader attaches `owner: head.owner`, and `finish_commit` re-uses `r.owner` for an unchanged tree [VERIFIED: store.rs:1394-1396]). With a non-empty log, each command leaves one small segment (a header plus its records); `mount` folds them at its next commit. Same rule for `--gc` (below).
- Close sequence: `meta.shutdown_wal()`, then `cs.close()` (gc.rs:206 and seed.rs:153 end this way) [VERIFIED: gc.rs `cs.close()?`, seed.rs `cs.close()?`].
- Decide first, open second. Resolve the selector, validate, and parse from the scanned `StoreState`; open the writable store only when a change will be made, so a refused command leaves no segment.
- Which `put_ref` path each command takes: protocol C walks the closure only for a target that is neither the head nor the target of a ref: `named = head == target || registry.iter().any(|e| e.target == entry.target)` [VERIFIED: store.rs:1580]. `root clone`, `pin add --ref`, `root set/unset` (same target) are "named": O(1), no walk. `pin add <hash>` and `root create` (a new commit nobody names) take the verify path; offline no GC runs, so `s0.active` is false and the verify decides (Finding 9).
- `root set/unset` and an owner entry: `put_ref` refuses the owner ref only when the new target differs from the head (`entry.id == r.owner && head != entry.target` -> `OwnerRef`) [VERIFIED: store.rs:1581-1583], so a property change of the owner (rename of `main`) is allowed.
- A command never needs a commit "after a ref change" for correctness; the commit is for tidiness and high-water (Finding 6).
- `--gc` after a delete: `gc_report` takes `lock_offline` itself and `flock` on a second handle of the same directory conflicts inside one process, so calling it from a command that already holds the lock refuses itself. Use the open-store entry point instead: `let roots = meta.gc_roots()?; gc::gc_on_open_store(&cs, &roots, false)?` [VERIFIED: gc.rs:112-121 signature and doc "on a store that the caller has open and holds the store lock for"; store.rs `pub fn gc_roots(&self)`]. Refuse `--gc` when `state.log` is not empty (the offline GC marks from the committed state and would free content that the un-replayed log refers to; `gc_report` has the same blind spot today, so say so in the help text rather than fix it here).

**Finding 4 - The empty commit (Q4).**

- Nothing builds an "empty commit" today. `seed` is the model: `DictMetadataStore::new(io)`, `attach_refs`, `commit()`, then `head_commit()` [VERIFIED: seed.rs:113-142]. Do the same on a scratch store sharing the open `Arc<Mutex<StoreIo>>`, with no WAL: `let s = DictMetadataStore::new(io.clone()); s.attach_refs(RefsInit { owner: RefId::NIL, node_id, head: None, registry: Registry::new() }); s.commit()?; let commit = s.head_commit()...`. A commit with no WAL writes the nodes, the commit object (no parent: `head` is `None`), and syncs the chunk store before returning [VERIFIED: store.rs:1385-1410 commit object built with `parents: head.map(...)`; the `cs.sync()` in `finish_commit`].
- "Empty tree" cannot mean literally empty maps: a mount needs the root directory inode. `DictMetadataStore::new` writes inode 1 and its `.`/`..` entries into otherwise empty maps [VERIFIED: store.rs:482-517]; the manifest, refcount and xattr maps stay at `prolly::empty_root` (`store.put(&encode_leaf(&[]))`) [VERIFIED: crates/prolly/src/tree.rs:315-317]. So the tree of an empty branch is: root inode 1 (mode `S_IFDIR | 0o755`, uid/gid of the creating process) plus `.` and `..`.
- Reuse (locked: "written once and reused") is **not achievable as built**: the root inode gets `mtime = ctime = now` (store.rs:503-509) and the commit carries `time: self.now_secs()` and the node ID [VERIFIED: store.rs:1396-1402]. Each `root create` therefore makes a new tree root and a new commit object (a few hundred bytes; the three empty maps are shared). Recommend: do not cache; accept one tiny commit per `root create` (Open Question 5). The alternative (fixed epoch time and uid/gid 0) would show 1970 in a mounted empty branch, which `new()` deliberately avoids ("shown as 1969").
- The new commit is not the head and no ref names it, so `put_ref` verifies its closure (a few objects) and publishes.
- ID: `RefId::new_v7(now_ms, content::random_bytes::<10>()?)` as `seed` does (seed.rs:110-112).

**Finding 5 - Registry changes (Q5).**

What exists [VERIFIED: registry.rs:132-162 and the entry layout doc]: `RefEntry { id, kind, target, created_at, parent, props }`; `RefKind { Branch = 0, Tag = 1, Pin = 2, Temp = 3 }`; flags byte "bit 0: has parent; other bits must be 0" (`const FLAG_PARENT: u8 = 1;`, registry.rs:112); limits `MAX_PROPS = 64`, `MAX_PROP_KEY = 64`, `MAX_PROP_VALUE = 1024` (registry.rs:92-96). The module doc says "Ref expiry is not stored in this phase" [VERIFIED: registry.rs:11-12]. The default is **a field of `Registry` and of the checkpoint** (`default: Option<RefId>`, `set_default`, checkpoint `has default` + 16 bytes) and `seed` sets it with `registry.set_default(Some(owner))` [VERIFIED: registry.rs:315-318,346-349; seed.rs:150]. `set_default` has no other caller outside tests (grep: seed.rs:150, segment_registry_tests.rs:551).

Needed changes:

1. **Default (ROOT-03, ROOT-05).** `RefPut`/`RefDel` cannot change the default; only a checkpoint (commit) can, and trap 1 limits commits. Recommend the locked wording literally: the default is a **property** of one branch (`default` = `1`). `Registry::apply_put` keeps the invariant in one place: if the entry has the `default` property, set the cached `default` to its ID and strip the property from the previous default entry; if the entry lacks it and was the default, clear the cache. Replay applies the same function, so "move the default" is one synced `RefPut`, atomic. `unset <ref> default` and `delete --force` of the default are then also expressible (a `RefPut` without the property, then `RefDel`). Consequences: `seed` puts the property instead of `set_default`; the checkpoint's separate default field goes (decode derives the cache; "default names no ref" check becomes "at most one entry has `default`"); `del_ref`'s `DefaultRef` check keeps reading `default_ref()`. `root clone` must not copy `default` or `expires`.
2. **Expiry.** Recommend a reserved property `expires` (decimal Unix seconds) instead of a struct field: no layout change, none of the 38 `RefEntry {` literals in 11 files change (grep count this session), `put_ref` already carries it in `RefPut`. A value that does not parse means "never expires" (fail safe: the pass never deletes on a parse error). `pin add --ttl` and a later `promote` (Phase 34, `unset expires`) need only `set`/`unset`. The alternative, a flag-bit field (`FLAG_EXPIRES = 2` plus 8 bytes after `created_at`), is the typed form: add `expires_at: Option<u64>` to `RefEntry` and fix 38 literals. Either works; the property is the smaller change (Open Question 6).
3. **High-water.** See Finding 6.
4. **Name rules (REG-04).** `validate_name(&str) -> Result<(), NameError>`: refuse empty; first byte `-`; any `char::is_control()`; more than 255 **bytes**; and any name that parses as a UUID (hyphenated 8-4-4-4-12, and also 32 hex digits, because the selector accepts both forms). Apply to `root create --name`, `root clone --name`, `pin add --name`, and `root set <ref> name <v>`. Do not NFC-normalize (no crate; REG-04 does not require it). A name is a property of at most `MAX_PROP_VALUE` (1024), well above 255.
5. **Selector resolution (REG-04, D16).** `Registry::resolve(&self, sel: &str, accept: impl Fn(RefKind) -> bool) -> Result<&RefEntry, SelectorError>` in this order: (a) a full ID (hyphenated or 32 hex) is an exact match; (b) exact `name` among entries whose kind is accepted; (c) hex prefix: strip `-`, require at least 6 hex digits, match against the 32-hex form (so a prefix may cross the first hyphen). More than one match in (b) or (c): `SelectorError::Ambiguous(Vec<Candidate>)` with ID prefix, kind, name per candidate, printed one per line; none: `NotFound`; a unique match of the wrong kind: `WrongKind` ("ref X is a pin; this command takes branch, tag or temp"). A scan over at most 16,384 entries is enough; no index. A name that looks like hex of 6+ digits is a name first (D16 order); a name-vs-prefix clash is therefore resolved by the name.
6. **Shortest unique prefix.** The registry iterates in ascending ID, so for each ID compute the common hex-digit prefix with its predecessor and successor; the display length is `max(lcp_prev, lcp_next) + 1`, at least 6. One pass, no allocation per pair. UUIDv7 IDs created within the same few minutes share the leading time digits (digits 1-12 are the millisecond clock, digit 13 is the constant `7`), so expect 10-14 digits in a busy store; do not assume 6-8 [CITED: .planning/research/SUMMARY.md D16; PITFALLS.md Pitfall 15].
7. **TTL.** `parse_ttl("24h") -> Result<u64 seconds, TtlError>`: digits then one of `s|m|h|d|w`; refuse 0, no unit, overflow, and (PITFALLS P5) more than a fixed maximum such as 10 years; `expires = now.saturating_add(ttl)`. Absolute, never a duration (replay would add it again) [CITED: PITFALLS.md Pitfall 5].
8. **IDs and hashes in text.** A full commit hash is 66 hex digits (the tag byte first): `ObjectKey::to_hex` [VERIFIED: crates/slicefs-traits/src/key.rs:58-61]; there is **no `from_hex`** anywhere in the workspace (grep this session), so add `ObjectKey::from_hex` (66 digits, lowercase or uppercase, exact length; the tag byte is whatever it is) for `pin add <hash>`. Short hashes in `root log` are display only; because every key starts with the same tag byte, show a slice that skips it (for example hex digits 3-14) and print the full 66 digits in `--json`, since `pin add` needs the full hash.

**Finding 6 - Expiry pass and the clock (Q6).**

- There is no wall-clock trait. `gc_pacing::Clock` is a pacing clock: `fn now(&self) -> Duration` "since some fixed start" plus `sleep`; `RealClock(Instant)` [VERIFIED: gc_pacing.rs:123-128]. Do not use it. `DictMetadataStore` has `test_set_clock` for the commit time (`now_secs`) [VERIFIED: store.rs:1756-1772]. Recommend: the pass is `fn expire_pass(meta: &DictMetadataStore, store: &Path, now: u64) -> ExpiryReport` (library function, `now` passed in); the CLI computes `now` once from `SystemTime`, tests pass any value. No env-var hook (it would be a production back door). For one end-to-end binary test use `pin add --ttl 1s`, one 2 s sleep, then a second mutating command, and check `pin list`.
- Hook points (locked): (1) start of every mutating offline root/pin command, after the store lock and the open; (2) offline `gc`: in `gc_report` after `lock_offline` and `scan_store`, run the pass only when `due(registry, now)` is non-empty (the pure check), by opening the store through `open_offline` with the lock already held, then re-scan; (3) `mount::start`, after `replay_log` and its commit, using `fs.meta()` directly (WAL attached) and with the owner's root lock already taken, so the mount's own ref is "held" and skipped (the owner is also protected by `OwnerRef`).
- The pass: `candidates = registry.iter().filter(|e| expires(e) <= now)`; skip the owner, skip the default (a skipped ref prints one stderr note), `RootLock::try_acquire` each (held -> skip, note), then `meta.del_ref(&id)`; one synced `RefDel` per removal. `now` is read once before the loop. Readers never expire anything (PITFALLS Pitfall 4: "no lazy predicate in readers"); `root list`/`pin list` show the expiry time and may mark "expired, not yet removed".
- Skip rule: `if now < registry.high_water() { eprintln!("note: clock is behind ..."); return }`; equal proceeds.
- **Where the high-water time lives between checkpoints** (trap 5). `RefPut` carries a whole `RefEntry` with only `created_at`; `RefDel` is "exactly 16 bytes" (`parse_ref_del`, `SegmentEntry::RefDel(id) => 16` in `payload_len`) [VERIFIED: segment/mod.rs doc line 22 "RefDel payload (0x06): 16 bytes, the `RefId` of the ref to remove"]. Two ways:
  - **A (recommended, no record change):** `Registry.high_water: u64` is stored in the checkpoint (new field, `CHECKPOINT_VERSION` 1 -> 2, registry.rs:100). It is raised by `apply_put` (max with `created_at`), by `finish_commit` (max with the commit time; use `self.now_secs()` also when no new commit object is written, because `commit_time` is `None` for an unchanged tree, store.rs:1395), and by the pass (`meta.note_time(now)`). Offline commands persist it with their final `commit()` (Finding 3), so it survives whenever the write log is empty (the normal case). If the log is not empty, the commit is skipped and the pass's `now` is not persisted; the next commit does it. Sites: registry.rs (field, `note_time`, `high_water`, `encode_checkpoint`, `decode_checkpoint`, `checkpoint_len`, `CHECKPOINT_VERSION`, doc table), store.rs (`finish_commit` registry clone near line 1415, two accessors), tests that assert checkpoint bytes.
  - **B (exact per record):** add an 8-byte time to `RefDel` (16 -> 24 bytes) and to the removal call. Sites: segment/mod.rs doc :22, `payload_len` :589, encode :619, `parse_ref_del` :632-635; `WalEntry::RefDel` (wal/mod.rs:63); per_op.rs:313; `store.rs` `del_ref` (:1634-1649) and its 18 call sites (grep this session); `Registry::apply_del` (5 call sites). More churn for a window that only matters when the log is non-empty.
  Recommend A; flag B only if the owner wants the time on every removal record (Open Question 7).
- Not doing: the PITFALLS tombstone/undelete two-step. CONTEXT/SUMMARY D5 say it "can start smaller": explicit `RefDel` plus the guard. State the residual risk in the docs: a forward clock jump at the first pass is not caught (nothing recorded that time yet); the guard protects every later pass.
- Version bump (trap 7): the checkpoint layout changes, so `CHECKPOINT_VERSION` must change; `decode_checkpoint` already refuses an unknown version loudly ("unknown checkpoint version", registry.rs). Whether `FORMAT_NUMBER` (header.rs:28, `9`) also changes is the owner's call; CONTEXT says "still format 9 unless a layout must change" and also "no store backward compatibility", so recommend: bump `CHECKPOINT_VERSION` only, keep format 9 (Open Question 8).
- `rehash` rewrites the registry with `registry.remap_targets(...)` then `registry.encode_checkpoint()` [VERIFIED: rehash.rs:302-307], so any new `Registry` field is carried through a rehash with no change there. A `RefEntry` property (`default`, `expires`) is carried as well.

**Finding 7 - CLI layout and JSON conventions (Q7).**

- `Cli` has `#[arg(long, global = true)] pub json: bool` and `#[command(subcommand)] pub command: Cmd` [VERIFIED: cli.rs:30-38]. `--json` is already global, so `slicefs root list <store> --json` and `slicefs --json root list <store>` both work (tests `test_json_flag_after_subcommand`, cli.rs:585-596). Do **not** add a second `--json` to `root list`.
- `Cmd` is a flat enum (`Mount, Unmount, Seed, Gc, Rehash, Stats, Scrub`) [VERIFIED: cli.rs:41-253]; no nested subcommand exists yet. Add `Root { #[command(subcommand)] cmd: RootCmd }` and `Pin { #[command(subcommand)] cmd: PinCmd }`. Every store argument is a positional `store: PathBuf` (as `Gc`, `Stats`, `Scrub`). `RootCmd`: `Create{store, --name}`, `List{store, --kind}`, `Set{store, ref, key, value: Option<String>}`, `Unset{store, ref, key}`, `Clone{store, source, --name, --kind}`, `Delete{store, ref, --force, --gc}`, `Log{store, ref}`. `PinCmd`: `Add{store, hash: Option<String>, --ref, --name, --ttl}` (exactly one of `hash` and `--ref`: clap `conflicts_with` + a check), `List{store}`, `Rm{store, ref}`. `--kind` takes `branch|tag|pin|temp` (a `value_parser` or `ValueEnum`); `clone --kind` only `branch|tag`.
- `main.rs` repeats one arm shape per command: run, on `Err(e)` print `json_error(&*e)` (JSON: `{"error": "..."}` on stderr) or `slicefs <cmd> error: {e}`, exit 1 [VERIFIED: main.rs:11-14 and arms]. Add the two arms the same way (`slicefs root error: ...`). Keep exit code 1 for failures.
- JSON precedent: `stats` serializes a `#[derive(Serialize)]` struct with `serde_json::to_string_pretty` [VERIFIED: stats.rs:204-220]; scrub prints an object with named fields. `root list --json`: one object `{"schema": 1, "refs": [ { "id": "<36-char uuid>", "id_short": "...", "kind": "branch", "name": "main"|null, "target": "<66 hex>", "parent": "<66 hex>"|null, "created_at": <unix secs>, "expires_at": <unix secs>|null, "default": bool, "mounted": bool } ] }`. Field names beyond `schema` are discretionary. Text mode: a table, one row per ref; escape control characters in every printed property value and commit message (they are free text; trap 13).
- Subcommand parse tests follow the `Cli::try_parse_from([...])` pattern in cli.rs:560-620.

**Finding 8 - `root log` (Q8).**

- `read_commit(r, key)` is bounded: it opens the object, refuses a length over `MAX_COMMIT_BYTES` before reading, then reads at most that many bytes (about 72 KiB: `FIXED + 255 * 33 + MAX_MESSAGE`) [VERIFIED: commit.rs:165-178; MAX_MESSAGE 64 KiB, commit.rs:30]. Memory is O(1) per step.
- Walk: `key = ref.target`; loop `{ read_commit; print; match commit.parents.first() { Some(p) => key = *p, None => break } }`. First parent only; a commit with no parent ends the chain (the first commit of a store). No visited set: a content-addressed chain cannot cycle. Print each line as it is read (never collect), so a chain of millions prints in constant memory. An optional `--limit N`/`-n` is cheap and useful; not required.
- **Pruned detection:** `read_commit` maps **every** chunk-store error to `CommitError::Missing` (`let missing = |e| CommitError::Missing { key, reason: e.to_string() }`, commit.rs:169) [VERIFIED], so a damaged object or an I/O error would print as "pruned". Test `cs.contains(&to_id(parent))` first: absent -> print `(pruned) <hash>` and stop; present but unreadable -> a hard error naming the hash (Open to a different exit text). `CommitError::Bad` (not a commit) is also a hard error.
- Read-only chunk store (`content::open_read_only`), opened after the scan (Finding 1). A GC that runs meanwhile can only remove commits that are already unreachable by refs, which is the "pruned" case.
- Parents are weak: GC never reads or marks them [CITED: registry.rs `gc_roots` doc "Parents are weak: a commit's parents are never read or marked (CMT-03)"], so a parent that a GC freed is the normal end of a chain. A natural test: two commits on the default ref, run `gc`, then `root log` prints `(pruned)` for the first (its commit object is not a root).
- Time column: Unix seconds from `Commit.time`; text mode as UTC with the hand-written formatter. Node: the 16-byte node ID in hex (first 8 digits are enough in text).

**Finding 9 - IN-04, the raw-hash verify cost (Q9).**

- The path: `put_ref` -> `crate::gc::verify_closure(&self.cs, &entry.target, &commit.tree)` = `check_value(commit)` + `check_tree(tree)`, a full strict walk with `for_each_referenced` and a `contains` per chunk, no visited set, no stop [VERIFIED: store.rs:1604-1621 and gc/mod.rs:364-388]. Cost is O(state). The 32-REVIEW IN-04 says "Phase 33 ... should measure it" and "Phase 33 commands will call this path" [CITED: 32-REVIEW.md IN-04].
- Cheap measurement (a by-hand planner task; do not run in CI): add one `#[ignore]` test to `crates/metadata/tests/ref_scale_bench.rs` that reuses `bulk_store` and the store setup of `ref_scale` (lines ~90-105) and `edit_and_commit`: set `FILES` (default 1,000,000), make commit A (`edit_and_commit(.., 1)`) and commit B (`.., 2`; B is the head), then time `store.put_ref(tag(1, A))`. A is not the head and no ref names it, so it takes the verify path; also time `put_ref(tag(2, B))` (head: no walk) for contrast. This skips the 10,000-ref loop and the marks that made the full run take 1,194 s [CITED: docs/research/ref-scale.md "took 1,194 s in total"]. Command: `FILES=1000000 cargo test --release -p metadata --test ref_scale_bench raw_hash_verify -- --ignored --nocapture`. Caveat for the docs: that fixture's files share content (30,290 objects), so the `contains` part is understated against a store with many distinct chunks; say so in `docs/research/ref-scale.md` (new section "Raw-hash ref verify") and add the number to the raw-hash paragraph of `docs/design/limits.md` (about line 100) and `docs/user/limits.md`.

**Finding 10 - Validation Architecture:** see the section below.

### Pattern 1: Offline open (the shared function)
**What:** one function that, given a held `StoreLock`, returns a writable `DictMetadataStore` attached to the store's owner with a `NoWal` log.
**When to use:** every mutating command, offline `gc` when expiry is due, tests.
```rust
// Source: assembled from mount.rs:84-170 (steps 4-6) and tests/common/mod.rs load_attached
fn open_offline(store: &Path, _lock: &header::StoreLock) -> Result<Opened, Box<dyn Error>> {
    let state = metadata::segment::scan_store(&store.join("segments"))?;
    let head = state.head.ok_or("no committed state found in segments")?;
    let mut io = content::store_io(store)?;            // writable chunk store
    let io = Arc::new(Mutex::new(io));
    let mut meta = DictMetadataStore::load_from_root(io.clone(), &head.root)?;
    mount::check_head(&io, &head, &state.registry)?;   // make pub(crate)
    let node_id = /* node_of(header) as mount.rs does */;
    meta.attach_refs(RefsInit { owner: head.owner, node_id, head: Some((head.commit, head.root)), registry: state.registry.clone() });
    meta.set_wal(create_wal(WalConfig::NoWal, store, mount::next_segment_id(&store.join("segments")))?);
    Ok(Opened { meta, io, log_is_empty: state.log.is_empty(), registry: state.registry })
}
```

### Pattern 2: Root lock
```rust
// Source: header.rs:759-781 pattern (flock on an open handle, WouldBlock retry, Unsupported = no lock)
pub struct RootLock { _file: Option<File> }
impl RootLock {
    pub fn try_acquire(store: &Path, id: &RefId, shared: bool) -> io::Result<Option<RootLock>>;  // creates roots/<id>.lock
    pub fn is_held(store: &Path, id: &RefId) -> bool;   // File::open (no create); NotFound => false; try_lock() fails => true
}
```

### Anti-Patterns to Avoid
- **Calling `load_store` from a command:** creates/removes `mount.lock`.
- **Calling `meta.commit()` with a non-empty write log:** deletes un-replayed records.
- **Calling `gc::gc_report` while holding `lock_offline`:** the second handle's `try_lock` fails inside one process.
- **Evaluating `expires <= now` in a reader** (`root list`, `pin list`, `clone`, `gc` roots): expiry is a record, written once per pass.
- **Consulting `mount.lock` for "mounted".**
- **Creating lock files in `root list`:** use open-existing only.
- **Collecting `root log` into a Vec.**

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Durable registry change | a direct `SegmentWriter` append | `put_ref` / `del_ref` | Locked: the only registry writers; they carry protocol C, caps and owner/default checks |
| Empty tree | a hand-built root record | scratch `DictMetadataStore::new` + `commit()` (as `seed`) | Root inode, `.`/`..`, sync order all handled |
| Store exclusion | a new lock file | `header::lock_offline` | Exists, tested, same message family |
| Reading commits | a raw object parser | `metadata::commit::read_commit` | Bounded, validated, total decoder |
| GC after delete | a second GC driver | `gc::gc_on_open_store` with `meta.gc_roots()` | One root function (GC-01); no self-lock |
| JSON | string formatting | `serde_json` (`json!`/`Serialize`) | Escaping |

**Key insight:** the registry layer already enforces every safety rule the commands need; the CLI work is selection, validation, locking order and output.

## Common Pitfalls

### Pitfall 1: Commit deletes a crashed mount's log
**What goes wrong:** an offline command commits and `remove_segments_before` deletes un-replayed `Op` records.
**Why:** every commit installs a root and drops older segments, even with an unchanged tree.
**How to avoid:** commit only when `state.log.is_empty()`. Test: build a store with a pending log (the helpers in `registry_gc_tests.rs`/`common` make one: write without commit, drop), run `root create`, mount and replay, check the data is still there.
**Warning signs:** a segment count that drops after a root command on a store with a log.

### Pitfall 2: `root delete --force` of the default or the owner
**What goes wrong:** `del_ref` refuses the owner (`OwnerRef`) and the default (`DefaultRef`); `check_head` refuses a store whose owner ref is not in the registry ("the owner ref ... is not in the registry", mount.rs:264).
**How to avoid:** see Open Question 1. With the default as a property, clearing it first lets `del_ref` pass for a non-owner default.

### Pitfall 3: Default has no durable record
**What goes wrong:** `root set X default` writes a `RefPut` that does not change the checkpoint's default, so the move vanishes at the next scan.
**How to avoid:** Finding 5.1.

### Pitfall 4: Stale and false "mounted"
**What goes wrong:** using `mount.lock` (survives a crash) or the store lock (held by any offline command) as "mounted".
**How to avoid:** only `RootLock::is_held`; test with a bare `mount.lock` and with a bare `roots/<id>.lock` file (both `false`).

### Pitfall 5: flock inside one process
**What goes wrong:** two handles of one file conflict even in one process; a command that holds the store lock and calls something that takes it again refuses itself.
**How to avoid:** pass the held `&StoreLock` down; never call `gc_report`, `lock_offline` or `load_store` from inside a command.

### Pitfall 6: Segment listed, then gone
**What goes wrong:** a read-only command on a mounted store fails with `NotFound` right after a commit.
**How to avoid:** bounded retry in `read_registry` (Finding 1).

### Pitfall 7: Hex prefix traps
**What goes wrong:** 6 hex digits of a UUIDv7 are the clock; two refs made within about a minute collide. A name like `deadbeef` also looks like a prefix.
**How to avoid:** shortest-unique display; name before prefix; "ambiguous" lists candidates; test two refs created in the same second.

### Pitfall 8: Control characters in output
**What goes wrong:** free property values and commit messages can hold escape sequences that rewrite a terminal.
**How to avoid:** escape non-printing characters in all text output (use `escape_default` or `{:?}` on values); JSON escapes by itself.

### Pitfall 9: A pin by hash during a GC (online, Phase 35)
Not reachable offline: no GC runs, so `GcRunning` cannot occur. The binary maps `RefChangeError` to its existing text, which names the ref.

## Code Examples

### Selector resolution shape
```rust
// Source: designed from registry.rs (RefEntry/RefKind) and D16
pub enum SelectorError {
    NotFound(String),
    Ambiguous { sel: String, candidates: Vec<(RefId, RefKind, Option<String>)> },
    WrongKind { id: RefId, kind: RefKind },
    TooShort(String),   // fewer than 6 hex digits
}
impl Registry {
    pub fn resolve(&self, sel: &str, accept: impl Fn(RefKind) -> bool) -> Result<&RefEntry, SelectorError>;
}
```

### Delete order (all under `lock_offline`)
```rust
// resolve -> RootLock::try_acquire(id, exclusive)? (held => refuse "is mounted")
// if default or last branch: require --force
// if default: put_ref(entry without `default`)   // one synced RefPut
// del_ref(&id)?                                    // one synced RefDel (OwnerRef => Open Question 1)
// print "deleted <id>; last commit <66 hex>"
// if --gc && log empty: gc_on_open_store(&cs, &meta.gc_roots()?, false)
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| `snapshot` command | tags/pins via the registry | Phase 31 | `snapshot` removed; `pin add` is the user path |
| `mount.lock` = "is mounted" | per-root flock | this phase | `mount.lock` stays a crash marker only |

**Deprecated/outdated:** nothing used here is deprecated.

## Runtime State Inventory

Not a rename or migration phase: omitted.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | `meta.commit()` on a store loaded with `load_from_root` + `attach_refs(owner = head.owner)` + `NoWal` works offline and keeps the owner (read in store.rs:1385-1498, not run) | Finding 3 | A first spike test fails; fall back to no commit (records only) |
| A2 | An offline `commit()` with an empty log drops only the tiny per-command segments and old roots | Finding 3 | None expected; test asserts the registry equals the pre-commit registry |
| A3 | `File::try_lock` exclusive works on a read-only `File` (flock needs no write access) on macOS and Linux | Finding 2 | `is_held` would need `OpenOptions::write(true)` on the lock file; the file is ours, so safe either way |
| A4 | The 1M-file raw-hash verify takes seconds, not minutes (about the 3.95 s mark of the same tree plus `contains`) | Finding 9 | Only changes the documented number |
| A5 | Default as a property, `expires` as a property, high-water in the checkpoint only are acceptable to the owner | Findings 5, 6 | Planner picks the alternative named in each (all small) |
| A6 | A 10-year `--ttl` cap and refusing `0` | Finding 5.7 | Cosmetic; PITFALLS P5 suggests it |
| A7 | `Started` can hold `RootLock` and `stop()` order is as described (read from mount.rs:640-676; not run) | Finding 2 | Adjust drop order |

## Open Questions (RESOLVED)

Resolution of each question (CONTEXT numbers its research answers OQ1-OQ6 in its own order; the list below follows this file's order):
- Q1 (`root delete --force` of the default and the owner): RESOLVED in CONTEXT [Research OQ1]: clear the default first; for the owner, commit owner NIL first, only with an empty write log, else refuse with "mount once". Built by plan 33-06.
- Q2 (does a pending write log block changing commands): RESOLVED in CONTEXT [Research locking]: no; they write synced records and skip the commit; `--gc` and the owner delete are refused. Built by plans 33-02 and 33-06.
- Q3 (default as a property or a checkpoint field): RESOLVED in CONTEXT [Research OQ2]: a reserved `default` property. Built by plan 33-03.
- Q4 (empty commit reuse): RESOLVED in CONTEXT [Research OQ4]: one small commit per `root create`, no reuse. Built by plan 33-02.
- Q5 (high-water placement): RESOLVED in CONTEXT [Research OQ3]: option A, a checkpoint field. Built by plan 33-03.
- Q6 (expiry as a property or a typed field): RESOLVED in CONTEXT [Research OQ5]: a reserved `expires` property. Built by plan 33-03.
- Q7 (version numbers): RESOLVED in CONTEXT [Research OQ6] (FORMAT_NUMBER stays 9) and plan 33-03 (CHECKPOINT_VERSION 1 -> 2).
- Q8 (full hashes for `pin add`): RESOLVED in plan 33-07: `root log` text shows the short hash (hex digits 2..14), `--json` the full 66 digits; `docs/user/roots.md` (plan 33-11) tells users to take the hash from `--json` or to use `pin add --ref`.

1. **`root delete --force` of the default (and the owner).**
   - What we know: `del_ref` refuses the owner (`RefChangeError::OwnerRef`) and the default (`DefaultRef`) [VERIFIED: store.rs:1639-1644]; seed makes owner == default == the only branch [VERIFIED: seed.rs:147-150]; `check_head` rejects a head whose owner ref is gone [VERIFIED: mount.rs:252-265]; this mount (Phase 33) still mounts the head of the last root, which belongs to the owner.
   - What's unclear: with `--force`, how is a deleted owner handled before Phase 34 changes mount.
   - Recommendation: keep `del_ref` as is. Clearing the `default` property first removes the `DefaultRef` obstacle (needs Finding 5.1). For the owner: allow only when `state.log.is_empty()`, attach with `owner: RefId::NIL`, `del_ref`, then `commit()`: the new `RootUpdate` has owner NIL, `check_head` accepts NIL ("if head.owner != NIL"), and the store mounts as a detached head until Phase 34. If the planner prefers no such path in this phase: refuse the owner always ("a mount follows this ref until `mount --root` exists") and test `--force` on a non-owner default (create B, `set B default`, `delete B --force`). In that case "last branch" is always the owner and `--force` is only reachable through the default path; state it in help.
2. **Does a pending write log block mutating commands?** Recommend: no. They run, leave synced records, and skip `commit()`. `--gc` is refused with a pending log. (Matches CONTEXT: a clone takes the last committed state.)
3. **Default as property vs the checkpoint field.** Recommend the property (Finding 5.1); the fallback is a commit-only default move, which fails with a pending log.
4. **Empty commit reuse.** Locked text says "written once and reused". Not achievable without fixed time/uid (Finding 4). Recommend: no reuse, one small commit per create. Needs the owner's nod because it changes a locked line (reversible, cosmetic).
5. **High-water placement:** Option A (checkpoint only) vs B (time on `RefDel`). Recommend A.
6. **Expiry as property vs typed field.** Recommend property.
7. **Version numbers.** `CHECKPOINT_VERSION` 1 -> 2 is required by the layout. Does `FORMAT_NUMBER` 9 change? Recommend no (decode fails loudly on an old checkpoint; no stores are in use). Owner's call.
8. **`root log` and `pin` discoverability of full hashes.** `pin add` needs 66 hex digits; recommend `root log` prints the full hash in `--json` and the planner decides the text width.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Rust toolchain (cargo) | build and host tests | not probed (host toolchain is in `$HOME/.cargo/bin` per the task's test command) | pinned `RUST_STABLE` in CI [CITED: 32-REVIEW.md "pinned `RUST_STABLE` 1.100.0"] | - |
| Docker (OrbStack) | `scripts/docker-linux-test/run.sh test` | not probed (prior phases ran it) | - | host tests only for quick feedback |
| FUSE | none: all Phase 33 tests run without a mount | n/a | - | - |

**Missing dependencies with no fallback:** none identified. Never run `run.sh` without a mode [CITED: scripts/docker-linux-test/run.sh `${1:-all}` default is `all`].

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust built-in tests; `proptest` in `metadata`; binary tests via `env!("CARGO_BIN_EXE_slicefs")` (pattern: scrub_report_tests.rs:31,123) |
| Config file | none (workspace Cargo) |
| Quick run command | `export PATH="$HOME/.cargo/bin:$PATH"; timeout 600 cargo test -p slicefs-cli --test root_commands_tests </dev/null` |
| Full suite command | `scripts/docker-linux-test/run.sh test` (always pass a mode) |

Other quick commands: `timeout 300 cargo test -p metadata --lib registry </dev/null`; `timeout 600 cargo test -p slicefs-cli --test pin_expiry_tests </dev/null`; `timeout 300 cargo test -p slicefs-cli --lib cli </dev/null`; regressions `--test registry_gc_tests`, `--test mount_lifecycle_tests`, `-p metadata --test segment_registry_tests`.

### Phase Requirements -> Test Map
| Req ID / Criterion | Behavior | Test Type | Automated Command | File Exists? |
|--------------------|----------|-----------|-------------------|-------------|
| ROOT-01 / C1 | `root create` prints a UUIDv7 ID (version nibble 7); target commit reads, has no parent, tree has inode 1 and no other entry | binary + lib | `cargo test -p slicefs-cli --test root_commands_tests create` | Wave 0 |
| ROOT-02 / C1 | `list` columns, `--kind`, `--json` has `schema`, full IDs, full hashes, `mounted` | binary | `... root_commands_tests list` | Wave 0 |
| ROOT-02 | shortest unique prefix: min 6, grows for same-second IDs, equals unique | unit | `cargo test -p metadata --lib registry::tests::short_prefix` | Wave 0 |
| ROOT-03 / C1 | `set/unset` name and a free key; target unchanged (same hash before and after); `set default` moves; reserved-key rules | binary | `... root_commands_tests set` | Wave 0 |
| REG-04 / C2 | name rules (empty, `-x`, control char, 256 bytes, UUID text refused; 255 ok); full ID, prefix>=6, unique name; ambiguous lists candidates; wrong kind | unit + binary | `cargo test -p metadata --lib registry::tests::resolve`; `... root_commands_tests selector` | Wave 0 |
| ROOT-04 / C3 | clone makes a ref at the same commit with `parent` = it; object count unchanged; delete source, GC, clone still reads (pattern: registry_gc_tests.rs) | binary + lib | `... root_commands_tests clone` | Wave 0 |
| ROOT-05 / C3 | delete prints last hash; refuses default/last branch without `--force`; refuses a held lock; `--gc` frees; refused with a pending log | binary | `... root_commands_tests delete` | Wave 0 |
| ROOT-07 / C3 | `log` prints the chain newest first; `(pruned)` after a GC freed the first commit; damaged parent is an error, not "pruned" | binary + lib | `... root_commands_tests log` | Wave 0 |
| PIN-01 / C4 | `pin add --ref` and `pin add <hash>` (66 hex; bad hash, non-commit refused with the ref named); `pin list` only pins; data survives GC after the branch moves on; `pin rm` then GC frees | binary + lib | `... pin_expiry_tests pin` | Wave 0 |
| PIN-02 / C4 | injected `now`: expired removed (one `RefDel` each), not-yet kept, `now < high_water` skips with a note and removes nothing, `now == high_water` proceeds, held ref skipped, owner/default skipped, high-water survives a commit and a reload | lib | `cargo test -p slicefs-cli --test pin_expiry_tests expiry` | Wave 0 |
| PIN-02 | end to end: `pin add --ttl 1s`, sleep 2 s, next mutating command removes it | binary (one short sleep) | `... pin_expiry_tests ttl_end_to_end` | Wave 0 |
| MNT-02 / C5 | a held `roots/<id>.lock` (test process) -> `list --json` mounted true, delete refuses, expiry skips; bare lock file -> false; bare `mount.lock` -> false; `mount::start` in-process holds the owner lock until `stop()` | binary + lib | `... pin_expiry_tests mounted` | Wave 0 |
| Offline scope / Q1 | mutating command refused while `lock_offline` is held (message names live changes); read-only commands work; read while a commit rotates segments (retry) | binary + lib | `... root_commands_tests lock` | Wave 0 |
| Pitfall 1 | pending write log + `root create`: no commit, log replays intact at the next mount | lib | `... root_commands_tests pending_log` | Wave 0 |
| Checkpoint | v2 round trip with `high_water`, default/expiry props, decode errors total (proptest) | unit | `cargo test -p metadata --lib registry` and `--test segment_registry_tests` | extend |
| CLI parse | nested subcommand parsing, `--json` global | unit | `cargo test -p slicefs-cli --lib cli` | extend (cli.rs tests) |
| IN-04 | raw-hash verify time at 1M files | by hand | `FILES=1000000 cargo test --release -p metadata --test ref_scale_bench raw_hash_verify -- --ignored --nocapture` | Wave 0 (add test) |

### Sampling Rate
- **Per task commit:** the quick command of the file touched (`--lib registry`, or the one test file), `</dev/null`, with `timeout`.
- **Per wave merge:** `cargo check --workspace --all-targets` plus the three CLI test files and `registry_gc_tests`, `mount_lifecycle_tests`, `segment_registry_tests`.
- **Phase gate:** `scripts/docker-linux-test/run.sh test` green before `/gsd-verify-work`. Do not run the Boost mount or the IN-04 bench in CI.

### Wave 0 Gaps
- [ ] `crates/slicefs-cli/tests/root_commands_tests.rs`, `pin_expiry_tests.rs` (new): seed with `slicefs_cli::seed::run_seed`, run the binary, build pending-log and held-lock states with the helpers in `tests/common/mod.rs` (`mod common;`)
- [ ] unit tests in `registry.rs` for names, selectors, prefixes, TTL, checkpoint v2
- [ ] `ObjectKey::from_hex` and `RefId` hex-prefix parser (no `from_hex` exists today)
- [ ] `raw_hash_verify` `#[ignore]` test in `ref_scale_bench.rs`
- [ ] Framework install: none

## Security Domain

`security_enforcement` is not set to false in `.planning/config.json` (the file has no such key) [VERIFIED: .planning/config.json read this session], so this section applies.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | local CLI; access is file-system permissions on the store |
| V3 Session Management | no | - |
| V4 Access Control | yes (local) | store and `roots/` created with the process umask; commands refuse a store they cannot lock; `header::check(Want::Write)` refuses a read-only-flagged store |
| V5 Input Validation | yes | `validate_name`, hex parsers with exact lengths, `parse_ttl` with bounds, property limits (`MAX_PROP_*`, `entry.validate()`), selector refusal below 6 digits |
| V6 Cryptography | no | IDs come from `content::random_bytes` (existing), no new crypto |

### Known Threat Patterns

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Terminal escape sequences in names, property values, commit messages | Tampering / Spoofing | refuse control characters in names; escape all other free text in human output; JSON escapes |
| Path from an ID in `roots/<id>.lock` | Tampering | the path is built from a parsed 16-byte `RefId` printed as hex, never from user text |
| Ambiguous selector deleting the wrong ref | Tampering | strict "ambiguous" failure with candidates; delete never takes a prefix below 6 digits |
| Clock jump expiring everything | Denial of service / data loss | high-water guard; one `now` per pass; explicit `RefDel`; documented residual risk for the first pass |
| Type confusion of a pin target | Tampering | `put_ref` reads the target as a commit (`NotACommit`); no byte sniffing |
| Race: delete vs mount | Tampering | store lock, then the root lock, before the record is written |
| Un-replayed log lost by an offline commit | Data loss | commit only with an empty log (Pitfall 1) |

## Sources

### Primary (HIGH confidence): files read this session
- `crates/metadata/src/registry.rs` (checkpoint and entry layout, `RefKind`, constants, `Registry`, `gc_roots`)
- `crates/metadata/src/store.rs` (`RefChangeError`, `put_ref`, `del_ref`, `log_registry_change`, `finish_commit` registry copy, `new`, `attach_refs`, `test_set_clock`)
- `crates/metadata/src/segment/mod.rs` (`scan_store`, `RecordType`, `StoreState`, `WriteLog`, `segment_paths`), `segment/reader.rs`
- `crates/metadata/src/wal/mod.rs` (`WalStrategy`, `WalConfig`, `rotate_segment`, `remove_segments_before`, `create_wal`), `wal/per_op.rs`
- `crates/metadata/src/commit.rs` (`Commit`, `read_commit`), `crates/prolly/src/tree.rs` (`empty_root`)
- `crates/slicefs-cli/src/{mount.rs,gc.rs,header.rs,stats.rs,scrub.rs,seed.rs,cli.rs,main.rs,content.rs,gc_pacing.rs,rehash.rs,locks.rs,lib.rs}`
- `crates/slicefs-cli/tests/{common/mod.rs,registry_gc_tests.rs,scrub_report_tests.rs,mount_lifecycle_tests.rs,gc_cli_tests.rs}`, `crates/metadata/tests/ref_scale_bench.rs`
- `.planning/{REQUIREMENTS.md,ROADMAP.md,config.json}`, `.planning/research/{SUMMARY.md (D3,D4,D5,D11,D16),PITFALLS.md (Pitfalls 4, 5, 15, 16)}`, `.planning/phases/32-*/32-REVIEW.md` (IN-04, WR-03), `docs/research/ref-scale.md`, `docs/design/{write-log.md,limits.md}`, `scripts/docker-linux-test/run.sh`

### Secondary / Tertiary
- none (no web research by design)

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH, no new dependency.
- Architecture (locks, offline open, read path): HIGH, traced through the code; the commit-with-empty-log step (A1) is read, not run, so the first task should be a spike test.
- Registry layout changes: MEDIUM, three reversible recommendations with named alternatives.
- Pitfalls: HIGH for the commit/log, default and delete findings (each traced to lines); MEDIUM for the verify-cost number (not measured).

**Research date:** 2026-11-30
**Valid until:** 2026-12-30 (code-derived; changes only if Phases 34-35 reshape mount or the registry first)
