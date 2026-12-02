# Phase 35: Root commit and live operations - Research

**Researched:** 2026-12-01
**Domain:** Rust daemon IPC (file spool), commit path of the metadata store, flock-based online/offline choice, GC lock interplay
**Confidence:** HIGH for the code facts (all read this session, cited by file:line); MEDIUM for the proposed fixes of the flagged decisions (reasoned from the code, not yet run)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

#### Carried from Phases 31-34 (not reopened)
- Commit objects (`commit.rs`) have an optional message (`MAX_MESSAGE`); a commit and the registry move together in one `RootUpdate`. Small registry changes are `RefPut` / `RefDel` through `append_registry_segment`, which syncs and never rotates the log.
- Offline commands use `with_offline_store` and commit only when the write log is empty; `recover_pending_log` replays a crash log onto its owner and commits it.
- A writable mount holds the exclusive store lock and `roots/<owner>.lock`; a tag, pin or ro_compat mount is read-only (EROFS) and runs no commit timer.
- The expiry pass runs at the start of each changing command with one `now` and the high-water guard.
- Selector rules, `--json` with a schema version, the PROPS filter and the messages of Phase 33 stay.
- Phase 34 review IN-01 (skipped): the root lock of the mounted ref is taken after the start writes the switch record and a temp or rescue ref. The planner checks whether a `ctl/` request can reach that window and fixes the order if it can.

#### Decided autonomously (reversible)
- [root commit target] Q: "Which ref does `root commit` commit when `<ref>` is left out?" → Selected: "online: the mounted ref; offline: the default branch" — ROOT-06.
- [root commit kinds] Q: "Which kinds can be committed?" → Selected: "branch and temp; a tag or a pin is refused with a clear message (a tag is a fixed commit)".
- [Offline commit] Q: "What does an offline `root commit` do?" → Selected: "take the store lock, run `recover_pending_log` (replay a crash log onto its owner and commit), then commit the selected ref; the printed hash holds the replayed writes when the log belonged to that ref; an unmounted ref has no other uncommitted state, so with no log it prints the existing target hash and writes nothing" — SC2.
- [Online commit] Q: "What does `root commit` on a mounted store do?" → Selected: "a `ctl/` request; the mount commits its owner ref with the same commit function as the commit timer and unmount, and replies after the objects and the record are synced; a ref other than the mounted one has no uncommitted state, so the reply is its existing target hash with no write" — SC1, SC3.
- [No change] Q: "Commit with no change?" → Selected: "when the tree root equals the head commit's tree, print the existing head hash and write nothing, also with `-m`" — SC1.
- [Message] Q: "`-m MSG`?" → Selected: "stored in the commit object's message field; longer than `MAX_MESSAGE` is refused before any write; an empty message is the same as none".
- [--snapshot] Q: "`--snapshot [--name N]`?" → Selected: "after the commit returns, make a tag at the returned hash (also when there was no change), with the selector and name rules of `root create`; `--name` without `--snapshot` is refused by the command line; the output shows the commit hash and the tag ID".
- [Durability] Q: "When does `root commit` return?" → Selected: "only after the objects, the `RootUpdate` and the registry record are synced, so `kill -9` right after the return keeps the commit (test: in-process crash after return, then reopen)".
- [Spool layout] Q: "`ctl/` file names and states?" → Selected: "`ctl/` is mode 0700, made at mount start; the client writes `<uuidv7>.req.tmp` and renames it to `<uuidv7>.req`; the server renames it to `<uuidv7>.running`, runs it, writes `<uuidv7>.res.tmp` and renames it to `<uuidv7>.res`, then removes `.running`; the client reads `.res` and removes it; JSON with a schema version field; 200 ms poll on both sides (no inotify)" — LIVE-01, D17.
- [Stale files] Q: "Stale spool files?" → Selected: "mount start removes every file in `ctl/` before the server thread starts" — SC3.
- [Server thread] Q: "Which thread serves requests?" → Selected: "one new `ctl` thread, separate from the GC thread, the flusher and the commit timer; started only on a writable or read-only mount (both: list works on read-only); stopped at unmount before the final commit" — SC3. Research must confirm that a request does not wait for a whole GC (which locks a GC holds, and for how long) and name any wait that remains.
- [Online vs offline] Q: "How does a command choose?" → Selected: "it tries the offline store lock first; on success it runs offline; when the lock is busy and the mount heartbeat or `mount.lock` names a live mount, it sends a `ctl/` request; otherwise it gives the existing store-in-use message; the existence of `mount.lock` alone never decides" — LIVE-02, P10.
- [Which commands go online] Q: "Which commands use the spool?" → Selected: "all of them: `root create|list|set|unset|clone|delete|commit` and `pin add|list|rm`, so list output shows the mount's own registry state" — SC3.
- [Client wait] Q: "How long does the client wait?" → Selected: "no fixed timeout; each poll checks that the store lock is still held; when the mount is gone, the client stops with a message that names the request file; Ctrl-C leaves the request, and the next mount start removes it".
- [Read-only mount] Q: "Registry change on a read-only mount?" → Selected: "refused by the server with a clear message that names the read-only mount; `root list` and `pin list` work" — LIVE-02.
- [no-wal] Q: "`--wal-strategy no-wal` mount?" → Selected: "registry changes still sync their record before the reply (they use `append_registry_segment`, not the write log); `root commit` syncs as on any mount" — SC4.
- [Delete online] Q: "`root delete` of the mounted ref?" → Selected: "refused as a held ref, as offline; `--force` does not override a mount's own ref".
- [Clone of the mounted ref] Q: "Clone source state?" → Selected: "the last committed state of the source; run `root commit` first for the current state; no `--commit` flag on `clone`" — D18.
- [Tests] Q: "How are live operations proved?" → Selected: "in-process tests that start a mount (as in Phase 34) and call the client functions; one test runs a request while a GC holds its locks; the Docker smoke mode `roots-smoke` gains a live `root commit` and `root create` against a real mount".

### Claude's Discretion
- Exact messages, JSON field names, module names (`ctl.rs` client and server), the poll interval constant name.

### Deferred Ideas (OUT OF SCOPE)
- `root clone --commit` (commit the source first).
- A socket transport (#87).
- Two mounts of one store (#92).
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| ROOT-06 | `slicefs root commit <store> [<ref>] [-m MSG] [--snapshot [--name N]]` commits the current state now and prints the new commit hash; it returns only after the objects and the record are synced; `--snapshot` also makes a tag at that commit; on an unmounted ref it replays a write log left by a crash and then commits (#91). | Q1 (commit path, message plumbing, no-change test, durability), Flags F3-F5, Pattern 1 and 2, plans 35-01, 35-02, 35-04 |
| LIVE-01 | On a mounted store, the root and pin commands go to the mount through a `ctl/` request spool (one file per request, atomic rename, UUIDv7 names, a result file, stale requests removed at mount start), served by a thread that is not the GC thread. | Q2 (lock waits), Q3 (offline driver reuse), Q5 (IN-01), Pattern 3 and 4, Flags F1, F2, F6, F9-F11, plans 35-03, 35-05, 35-06, 35-07 |
| LIVE-02 | A command decides online versus offline by the store flock (it tries the offline lock first); a read-only mount refuses registry changes with a clear message. | Q4, Q7, Flags F6-F8, Pattern 4, plans 35-03, 35-05 |
</phase_requirements>

**Research note on a name in the decisions:** `append_registry_segment` does not exist in the code (`grep -rn append_registry_segment crates` finds nothing). The function that does exist is `put_ref` / `del_ref` → `log_registry_change` → `WalStrategy::log_durable` (`store.rs:1558-1681`, `wal/mod.rs:123-127`). It has the promised behaviour: it syncs the record and never rotates the log. Plans should name the real functions.

## Project Constraints (from CLAUDE.md and the owner memory)

There is no `./CLAUDE.md` in the repo. The user's global `~/.claude/CLAUDE.md` and the project memory give these rules. They have the authority of locked decisions:

- Every commit ends with exactly `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` (owner rule; it overrides a harness line that names another model). Check with `git log -1 --format=%B`.
- Never mount on the macOS host. Live Linux FUSE runs only in OrbStack Docker (`scripts/docker-linux-test/run.sh`). FUSE-T cannot run there.
- Shell: `export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"`, `</dev/null` on each command, `timeout`, foreground calls under 600 s.
- Short test waits; the Boost mount run only by hand or on main/ci; merge on CI green.
- No store backward compatibility work (no deployments). Do not do work before it is needed (no user-protection work until someone is affected).
- Global decentralized goal: per-file daemon memory bounded, never O(file size); no whole map in RAM.
- Reversible technical choices: decide, and report; one-way doors go to the owner.
- Never mention GPL or licensing in public GitHub text.
- Parallel or background agents use their own git worktree (`workflow.use_worktrees` is `false` in `.planning/config.json`, so plans run in the main checkout, serial).
- A huge `target/debug/deps` slows each test binary start (16 s at 840k files); run `cargo clean` before suspecting a hang.
- "Avoid doing things with little to no value."

## Summary

The commit path that `root commit` needs already exists twice, and both copies are close to what the phase needs. The mount commits through `commit_timer::commit` (`commit_timer.rs:62-90`): sync the chunk store, take the commit gate exclusively, `commit_cut_begin`, drop the gate, `commit_cut_finish`. The offline path is `MetadataStore::commit` (`store.rs:2145-2149`). Both end in `finish_inner` (`store.rs:1329-1519`), which syncs the objects, then logs a synced `RootUpdate` that carries the registry checkpoint, under every `--wal` strategy (no-wal is `PerOpWal::without_ops`, which syncs roots and ref records: `wal/mod.rs:19-21`, `464`). Two things are missing: the commit message is fixed to `None` (`store.rs:1402`), and no caller gets back the commit key of *its own* commit. Both must travel in the `PreparedCommit` that the caller owns from `begin_commit` to `finish_commit`. A store-level slot would be eaten by a timer or GC-start commit.

The live spool is a new module and a new thread. The parts it calls are all there: `put_ref` / `del_ref` take `commit_lock`, write one synced record, and never rotate the log (`store.rs:1558-1681`). `expiry::run_pass` takes any `&DictMetadataStore` (`expiry.rs:64`). The registry, the owner and the head are readable from the mount's `fs.meta()`. A ctl request never waits for a whole GC. The GC holds the commit gate exclusively only for its start (one full commit under the gate, `filesystem.rs:2437-2476`). The mark holds no lock that a request needs. The sweep holds `ChunkStore.gc` (which only GC entry points take) and the chunk-store lock in short steps (about 108 ms at most, measured at 10M and 100M objects). One real exception: a `put_ref` whose target is a new commit (`root create`) or a raw hash (`pin add <hash>`) is refused with `GcRunning` while any GC runs (`store.rs:1611-1622`). For `root create` this is a defect of the online path (flag F1).

Several locked decisions do not fit the code as written. The planner must resolve them (section "Flagged decisions"):
- no mount heartbeat exists;
- `mount.lock` is empty and survives a crash;
- the final commit runs inside the FUSE `destroy`, before `Started::stop`;
- a ro_compat mount promises to write nothing, so it cannot have a `ctl/` directory;
- "no change writes nothing" is not what `finish_inner` does when changes cancel out;
- online `root set` of the mounted ref races with the commit timer;
- a promoted temp ref would be deleted at a clean unmount.

**Primary recommendation:** Thread an `Option<String>` message and the returned commit key through `PreparedCommit` (`begin_commit_with`, a `CommitOutcome`). Build offline `root commit` on `lock_offline`, `recover_pending_log`, then a pure decide (write nothing when nothing changes). Add a `ctl.rs` with one server thread that holds a flock on `ctl/server.lock` as the liveness signal. Refactor the `decide`/`act` closures of `roots.rs` and `pins.rs` over a small context that both `Offline` and the mount provide. The client prints with the same functions online and offline.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Parse `root`/`pin` args, validate inputs, print output | CLI process (client) | — | Same texts online and offline; the client prints with the existing `print_*` functions |
| Online vs offline choice | CLI process (client) | Kernel flock | Store lock first, then a server flock: only flocks are crash-proof (P10) |
| Request transport (`ctl/` spool) | Filesystem (store dir) | — | One file per request, atomic renames; replaced by #87 later |
| Serve a request (decide, act, expiry pass) | Mount daemon `ctl` thread | Metadata store (`DictMetadataStore`) | Only the mount owns the in-RAM registry and the write log while mounted |
| Commit now (online) | Mount daemon (commit gate + `commit_cut_*`) | Chunk store sync, WAL `install_root` | Same function as the timer and the GC start |
| Commit now (offline) | CLI process under `lock_offline` | `recover_pending_log`, `MetadataStore::commit` | No mount: the command owns the store |
| Registry record durability | Metadata store (`log_registry_change`) | WAL `log_durable` | Synced under every strategy, also no-wal |
| GC concurrency safety | Metadata store (`put_ref` protocol C) | Chunk store `gc_state`, touched set | Already built in Phase 32 |

## Answers to the seven research questions

### Q1. The commit path, and what `root commit` can share

**What exists.** Each item is VERIFIED by a Read this session:

- **Timer and online commit.** `commit_timer::commit(fs, gate, check_shutdown)`, `commit_timer.rs:62-90`:
  1. `let _ = fs.content().sync();` (no gate);
  2. `let all = gate.write()`;
  3. a second shutdown check;
  4. `let cut = fs.commit_cut_begin();`;
  5. `drop(all)`;
  6. `fs.commit_cut_finish(cut?)?`.

  Public wrappers:
  - `timed_commit` (`:46-48`), which always commits;
  - `commit_unless_shut_down` (`:56-58`), which gives `Ok(None)` after `fs.shutdown()`.

  The timer thread skips when `!fs.meta().has_uncommitted_changes()` (`:111-113`).
- **Cut.** `commit_cut_begin`, `filesystem.rs:4141-4196+`:
  - puts the streamed prefixes of open files into their manifests;
  - collects the RAM-only bytes (pending out-of-order writes, overlay extents) to log again after the cut;
  - calls `self.meta.begin_commit()?` (`:4196`).

  `commit_cut_finish` (`:4128-4133`) calls `self.meta.finish_commit(cut.prepared)`. `CommitCut` wraps the `PreparedCommit` (`filesystem.rs:1168-1170`: `pub struct CommitCut<'a> { prepared: metadata::store::PreparedCommit<'a>, }`).
- **`begin_commit`** (`store.rs:1249-1316`): takes `commit_lock` (`:1251` `let serial = self.commit_lock.lock();`), cuts the WAL, and takes the edits of the five maps. `commit_lock` is held from here to the end of `finish_commit`: the guard is the `_serial` field of `PreparedCommit` (`:175-177`).
- **`finish_inner`** (`store.rs:1329-1519`):
  1. applies the edits and writes the root node;
  2. decides the commit object (`:1392-1409`);
  3. copies the registry and moves the owner ref to the new commit (`:1415-1435`);
  4. syncs: `begin_put_sync`, `StoreIo::begin_commit_sync`, `cs.sync()`, `pre_root_sync` (`:1459-1469`);
  5. logs the `RootUpdate` with the registry checkpoint through `wal.install_root(cut, &seed)` (`:1474-1495`);
  6. sets `r.head` and `r.registry` (`:1499-1506`).

  The commit object is written with `message: None` (`:1402`, verbatim `message: None,`).
- **Unmount commit.** `SliceFsFilesystem::shutdown()` (`filesystem.rs:3829-3836`) sets `shut_down`, stops the flusher, takes the gate shared and runs `test_destroy` (`:5795-5827`). `test_destroy` calls `self.meta.commit()`, then `shutdown_wal()` and `content.close()`. It is called from the FUSE `destroy` callback, *before* `Started::stop` (`mount.rs:1196-1223`).
- **Recovery commit.** `recover_pending_log` (`mount_target.rs:204-236`):
  1. opens the head;
  2. replays with `oplog::replay_log`;
  3. runs `MetadataStore::commit(fs.meta())`, then `flush_wal`;
  4. closes with no commit;
  5. prints `Replayed ...` on **stdout** (`:234`).

  It needs a `RecoverOpts` (`:147-161`: `hash`, `wal_config`, `meta_cache_size`, `zstd_level`, `dirty`, `header`). Its doc says "Phase 35 `root commit` calls it too" (`:201-203`).
- **Offline commit.** `MetadataStore::commit` = `begin_commit` + `finish_commit` (`store.rs:2145-2149`). `commit_head()` (`:1755-1758`) commits, then *re-reads* `head_commit()`.

**The shared function.** `root commit` online and offline share `begin_commit` → `finish_inner`. Two changes are needed:

1. **The message** (F4). Add `message: Option<String>` to `PreparedCommit`, set by a new `begin_commit_with(message)`, with `begin_commit()` = `begin_commit_with(None)`. In `finish_inner`, use `p.message.take()` in the `Commit { .. }` literal at `:1397-1403`. Filesystem side: `commit_cut_begin_with(message)`. Timer side: a new pub `commit_timer::commit_now(fs, gate, message) -> Result<Option<CommitOutcome>, MetaError>` that shares the private `commit` body. The timer, the GC start and `test_destroy` pass `None`.
2. **The result.** `finish_inner` knows `commit_key` and whether it wrote a commit object (`commit_time.is_some()`, `:1406`). Return it, for example `CommitOutcome { root, commit, created: bool }` from a new `finish_commit_outcome`, and keep `finish_commit` for the old callers. Do **not** use `head_commit()` after the call: a timer commit can land in between, and its key would be returned under the wrong message.

**Objects, `RootUpdate` and registry, all synced.**
- Objects: `cs.sync()` and the pre-root sync (`store.rs:1459-1469`).
- `RootUpdate`: `install_root`. In `PerOpWal` this is `file.sync_all()` plus `write_root_segment` (`wal/per_op.rs:257-268`). In the buffered strategies (`wal/buffered.rs:262-282`, read): `write_held(true, ..)`, then `file.sync_all()?` (`:280`), then `write_root_segment`.
- Registry records between commits: `log_durable` = append + write_out + `flush_and_sync` (`wal/mod.rs:123-127`).

All of this holds under every `--wal` strategy. The `RootUpdate` carries the full registry checkpoint (`:1477`), so the commit and the registry move together.

**"No change" detection.** VERIFIED: `store.rs:1394-1395`:

```rust
Some((c, t)) if t == root_digest => (r.owner, c, None),
```

When the new tree equals the head tree, no commit object is written and the head commit is returned. The root record, however, is **still installed** (comment `:1388-1391`: "the root record is still installed, so the log generation closes and the older segments go"). See F3 for the consequence. Early test: `!fs.meta().has_uncommitted_changes()` (`store.rs:1527-1529`) is **not** enough on a mount: writes to an open handle do not bump `changes` (F3), so add a check for open handles with unflushed writes. A registry change does not bump `changes` (`put_ref` and `del_ref` never touch it), so a ref change alone does not count as a change.

**The message limit.** VERIFIED: `commit.rs:39-40`:

```rust
/// Largest message, in bytes.
pub const MAX_MESSAGE: usize = 64 * 1024;
```

`Commit::encode` asserts it (`commit.rs:83`: `assert!(msg.len() <= MAX_MESSAGE, "a commit message is at most MAX_MESSAGE bytes");`). The command must refuse a longer message before any write, or the daemon panics. An empty message is written as none (`commit.rs:61-62`, `77-78`).

### Q2. Locks of the GC thread, and every wait of a ctl request

Each item is VERIFIED from the cited lines.

**What the GC thread holds** (`online_gc.rs:281-329`, `filesystem.rs:2516-2603`, `chunk-store/src/lib.rs:2568-2575`):

| Phase of one GC | Lock held | For how long |
|-----------------|-----------|--------------|
| `gc_start_with`: `self.meta.wait_for_commit()` (`filesystem.rs:2437`) | waits for `commit_lock` (one running commit) | until the running commit ends |
| `gate_exclusive()` (`:2438`) → `gc_begin_full`/`gc_begin` → finish the open streams → **`commit_cut()` (a full commit, begin + finish)** → `flush_wal` → `gc_capture` → `drop(gate)` (`:2476`) | the commit gate **exclusively**; `commit_lock` inside `commit_cut` | one full commit (O(changed map nodes) plus the syncs; the timer doc says about 1.3 s at 78k files, `commit_timer.rs:13-14`) plus one WAL sync |
| `gc_begin*` | `ChunkStore.gc` mutex (`lib.rs:2279`, `2327`) | short |
| Mark (`live_exact_paced`, `metadata/src/gc/mod.rs:295-340`) | no gate, no `commit_lock`; the chunk-store lock per read | minutes on a big store; the pacer parks it at safe points (`:307`, `:334`) |
| Sweep (`gc_finish_*` → `gc_finish_mark`) | `ChunkStore.gc` mutex for the **whole** sweep (`lib.rs:2570` `let _one = self.gc.lock();`); the chunk-store lock `inner` in short holds | whole sweep for `gc`; `inner` at most about 108 ms per hold (measured: `docs/design/chunk-store.md:812-814`, "108 and 105 ms" at 10M and 100M objects) |
| Partitioned fallback (`gc_partitioned`, `:2544-2566`) | the start above **once per part** | one commit per part |

**Who takes `ChunkStore.gc`.** Only `gc_begin` (`:2279`), `gc_begin_full` (`:2327`), `gc_abort` (`:2435`) and `gc_finish_mark` (`:2570`). No commit, put, read, sync or `gc_state` takes it. `gc_state()` takes only `inner` (`lib.rs:2442-2445`).

**Waits of each ctl request** (none waits for a whole GC, with the one exception noted below the table):

| Request | Waits | Bound |
|---------|-------|-------|
| `root commit` (online) | (1) `content().sync()` with no gate: waits for `inner` holds; (2) `gate.write()`: waits for FUSE requests in flight, for a GC start's exclusive hold (one commit) and for the destroy work; (3) `commit_lock` in `begin_commit`: one running commit (timer or GC start); (4) its own finish: node writes plus the object sync plus the root sync | one GC-start commit plus one other commit plus its own commit; O(changed nodes), not O(GC) |
| `put_ref` (create, set, unset, clone, pin add, snapshot tag, expiry) | `commit_lock` (one commit); `refs` lock (no I/O); `gc_state()` (`inner`, up to about 108 ms during a sweep step); `log_durable` (one fsync); a raw-hash target also runs `verify_closure` with **no lock** | one commit plus one fsync; a raw-hash verify walk is O(state of the target) (minutes on a 1M-inode state, PITFALLS "Raw-hash verify walk") |
| `del_ref` (delete, pin rm, expiry) | `commit_lock` (`store.rs:1643`), one fsync | one commit plus one fsync |
| `RootLock::try_acquire` / `is_held` on a held lock | `LOCK_RETRY` 250 ms (`roots.rs:39`, `59-67`) | 250 ms per held lock |
| `list` | `refs` lock only (a registry copy) | none |
| Any request during a GC whose target is new or a raw hash | **refused** with `GcRunning` (`store.rs:1611-1622`), not blocked | returns at once, see F1 |

**Exception: nothing *waits* for a whole GC, but some calls *fail* for its whole length.** `put_ref` refuses any target that neither the head nor a ref names while `gc_state().active` (`store.rs:1619-1621`, text at `:441-446`: `"registry change refused: ref {id}{name}: a GC is running and target {target} is not the head and no ref names it; retry after the GC"`). `run_create` targets a new commit of an empty tree made just before (`roots.rs:510-519`). So online `root create` fails for the whole length of every GC. `pin add <raw hash>` also fails, which protocol C intends.

**Thread rank.** The ctl thread takes the gate (`Rank::Gate`) and `commit_lock` (`Rank::Rename`, `store.rs:543`) in the same order as the timer. It holds no lock across requests. No new lock is needed.

### Q3. The offline commands, and how to reuse them on the mount

VERIFIED by Read of `roots.rs:317-488`, `pins.rs:57-131`:

- `with_offline_store(store, decide, act)` (`roots.rs:433-488`):
  1. `require_store`, `header::check(Want::Write)`, `lock_offline` (it maps the "is in use" text at `:440-450`);
  2. `Now::read()`, `scan_store`;
  3. `decide(&View { registry, owner, log_is_empty, now })`, so a refusal writes nothing;
  4. `open_offline`;
  5. `expiry::run_pass(&off.meta, store, now.secs)`. When the pass removed refs, it runs `decide` again (`:457-476`);
  6. `act(&off, decided)`;
  7. `off.finish()`: commit only if `log_is_empty` (`:379-382`). On error, `off.abort()`.
- `Offline` (`:338-346`) has `meta`, `io`, `node_id`, `head`, `log_is_empty`.
- Which `act` closures use what:
  - `run_create`: `off.io` (a scratch `DictMetadataStore::new(off.io.clone())`), `off.node_id`, `off.meta.put_ref` (`:510-520`).
  - `run_set`, `run_unset`, `run_clone`, `run_add`: `off.meta.put_ref`.
  - `run_delete` and `run_rm`: `RootLock::try_acquire`, `off.meta.del_ref`, `lock.remove()`. `run_delete` also uses `off.detach_owner()` plus a commit for an owner delete, and `gc_on_open_store` for `--gc` (`:765-791`).
- The output is printed by the `run_*` functions after the driver returns (`print_line`, `serde_json::to_string`).

**On the mount:**
- `fs.meta()` is `&Arc<DictMetadataStore>` (`filesystem.rs:2002-2004`). The registry is in RAM: `meta.registry()`, `owner()`, `head_commit()`, `registry_epoch()` (`store.rs:1684-1717`).
- The mount's `Offline` equivalent is `{ meta: fs.meta(), io: fs.meta().io(), node_id }`.
- `node_id`: no getter exists on `DictMetadataStore`. Read it from the header with `mount::node_of(header::check(store, Want::Read)?.header.as_ref())` (the call `open_offline` makes, `roots.rs:360-361`), once at server start.
- On the mount, the segments hold the same registry as RAM: every change is a synced record, and every commit writes a checkpoint. The one difference is the in-RAM high-water time (`note_time`, durable at the next commit). So the online `list` is a consistency choice, not a correctness need.

**Recommended refactor (Pattern 3).** Split each `run_*` into three parts:
1. `parse`: client side, pure;
2. `decide(&View) -> D` and `act(&Ctx, D) -> Reply`, shared;
3. `print(Reply, json)`: client side.

`Ctx` is a small struct (`meta: &DictMetadataStore`, `io: &Arc<Mutex<StoreIo>>`, `node_id`, `store: &Path`) that both `Offline` and the server build. An online request carries the parsed operation (a serde enum) and gets back the `Reply` (a serde enum). The client prints it with the same function as offline. This keeps every message text identical (locked: "the messages of Phase 33 stay"). Driver steps that differ online:
- no `open_offline` and no `finish`. Each change is already synced, and the mount commits on its own schedule;
- `log_is_empty` online is "true": the mount's log is live, not a crash log. The two rules that read it (owner delete, `--gc`) are refused online anyway (see F9 and the held-ref rule);
- the expiry pass runs on `fs.meta()` (`expiry::run_pass` takes `&DictMetadataStore`, `expiry.rs:64`). It skips the mount's owner (`Skip::Owner`, `:87-96`). Its notes go to `eprintln!` (`:71-75`, `:78-83`, `:96`, `:106`, `:111`), so online they would print in the daemon's log, not to the user (F10).

### Q4. What exists for the online/offline choice

VERIFIED by Read of `header.rs:735-815`, `mount_lock.rs:1-50`, `online_gc.rs:61-104`, `gc.rs:176-190`:

- `lock_offline(store)` (`header.rs:793-797`) is the exclusive flock on the store directory, tried with a 250 ms retry (`try_store_lock`, `:759-772`). It is refused while a writable mount, a tag or pin mount (exclusive), a ro_compat mount (shared), offline `gc`/`seed`/`rehash`, or another root or pin command holds it. On a file system with no flock it returns `StoreLock { _dir: None }`: "no lock", and the command runs (`:774-780`).
- `store_lock_held(store)` (`:811-813`) = `matches!(try_store_lock(store, false), Ok(None))`. Its two costs:
  - when the lock is **held**, the call takes the 250 ms retry;
  - when it is **free**, the call **takes the exclusive lock** for a moment, and a mount that starts in that moment is refused "in use".
- `mount.lock` is an **empty** file (`mount_lock.rs:41-49`: `std::fs::write(&lock_path, b"")?`). A writable mount and a tag or pin mount make it. A ro_compat mount does not (`mount.rs:839-851`). A crash leaves it.
- **No mount heartbeat exists.** The only heartbeat is `gc.active`, refreshed only *during* a GC run (`online_gc.rs:76-95`, `311-313`).
- `slicefs gc` still decides by `store_path.join("mount.lock").exists()` (`gc.rs:182`). That is P10, out of scope here, but an online `--gc` that reuses `request_gc` inherits it.
- What a client can check on each poll, cheaply and crash-proof: **a flock that the server holds** (recommended, Pattern 4). The store lock does not work for this: it is also held by offline commands and by a mount that has not started its server yet, and probing it costs 250 ms.

### Q5. Phase 34 IN-01: can a ctl request reach the window before the root lock?

**No, if the server comes up at the end of `start()`.** Here is the order of `start()` (`mount.rs:689-969`):
1. `lock_for_write` (exclusive store lock + `mount.lock`, `:748`);
2. recovery, rescue, temp ref, `switch_head` (`:770-817`);
3. `open_at_head` (`:819`);
4. **the root lock** (`:858-873`);
5. the expiry pass and sweep (`:908-922`);
6. the flusher, GC and timer threads (`:927-952`).

A client can send a request only after it saw a live server. If the server's flock is taken in step 6, after the root lock, no request can run in the window of IN-01. Offline commands cannot reach it either: the exclusive store lock is held from step 1.

The planner should:
- start the ctl server after `root_lock` is taken (with the other threads);
- add a comment at `mount.rs:854-873` that ties the late root lock to "the ctl server starts after this line";
- not reorder the start. The reorder was judged unsafe in `34-REVIEW-FIX.md` ("Skipped Issues"), and it is not needed.

Related, 33-REVIEW IN-09 (a lock file unlinked while held: `roots.rs:80-90`, `122-124`). Online, every root-lock taker except `is_held` runs inside the mount process, which holds the exclusive store lock, and the single ctl thread runs them one at a time. So IN-09 stays unreachable in Phase 35. [VERIFIED: reasoning over `roots.rs:80-124`, `expiry.rs:101-110`, `roots.rs:767`, `pins.rs:117`]

### Q6. How to test in-process, and how to extend `roots-smoke.sh`

VERIFIED by Read of `mount_roots_tests.rs:1-200`, `mount.rs:557-591`, `roots-smoke.sh`:

- `slicefs_cli::mount::start(store, &StartArgs, None)` and `Started::stop()` run a mount in the test process with no FUSE. `StartArgs::default()` gives `commit_interval_secs: 0` (no timer) and `gc_interval_secs: 0` (the GC thread runs only on request; `online_gc.rs:288-292`).
- Helpers to copy:
  - `seeded()`, `scan()`, `head()`, `segment_listing()`, `target_of()`, `write_file()` (FUSE handlers), `file_in()`;
  - `crash(started)` = `flush_wal` + `stop` (`mount_roots_tests.rs:141-145`);
  - `unmount(started)` = `shutdown` + `stop` (`:147-151`).
- A **client in the same process** works. `lock_offline` opens a new directory handle, and its flock conflicts with the mount's handle (flock is per open file description). The Phase 34 tests already rely on this for `RootLock::is_held` in-process. [ASSUMED for the store-lock case: same mechanism, not run this session.] The binary (`env!("CARGO_BIN_EXE_slicefs")`, `:57-59`) also works as a client of an in-process mount (cross-process flock).
- **Durability test.** `crash()` calls `flush_wal()` first. The `root commit` durability test must **not** call it. Stop with no `shutdown` and no `flush_wal`, then scan, and assert `head.commit == printed hash` and `file_in(...)` has the bytes. Use `commit_interval_secs: 0`, or the timer can make the commit.
- **GC test.** `SliceFsFilesystem::gc_online_paced(full, stop, mark_pacer, sweep_pacer)` is pub (`filesystem.rs:2516`). A test pacer whose `at_safe_point` signals "parked" and blocks on a channel holds a real GC:
  - in the mark: `at_safe_point` is called per meta root and per value (`metadata/src/gc/mod.rs:307`, `334`);
  - in the sweep: called per pack group, at least once (`chunk-store/src/lib.rs:2741-2748`).

  While it is parked, `gc_state().active` is true and the sweep variant holds `ChunkStore.gc`. Run every ctl request then and assert that each returns. Release, join.
- `roots-smoke.sh` already has `mount_bg`, `unmount_wait`, `step` and an EXIT trap. Add a third block:
  1. mount `main` writable in the background;
  2. write a file;
  3. `$B root commit $R/store -m live` → the hash, 66 hex digits;
  4. `$B --json root list` shows `main` at that hash;
  5. `$B root create $R/store --name live2` → an ID; `root list` shows it, also with the mount running;
  6. unmount; `$B root log $R/store main` shows the message `live`.

  Time limit per step about 10-15 s (Phase 34 used 5-15 s).

### Q7. Read-only mounts and `--wal-strategy no-wal`

- **Tag or pin mount of a writable store.** Exclusive store lock and `mount.lock` (`mount.rs:821-837`). `load_read_only_at` attaches the registry with the tag as owner and **no write log** (`mount.rs:309-337`). `fs.is_read_only()` is true (`filesystem.rs:1678`, set at `mount.rs:887`). A `put_ref` there would fail with `NoWriteLog` (`store.rs:1668-1670`). The server must refuse every change *before* that, with the read-only text, and serve `list`. `root commit` of its own ref is refused (a tag or pin kind). `root commit <other ref>` replies with the target (no write).
- **ro_compat mount** (a store that this release can only read). Shared store lock, no `mount.lock`, and "Nothing on disk changes" (`mount.rs:220-224`, test `ro_compat_mount_writes_nothing`). Making `ctl/`, `server.lock` or `.res` files there breaks that promise (F7).
- **no-wal.** `WalConfig::NoWal` = `PerOpWal::without_ops` (`wal/mod.rs:464`). It "drops request (`Op`) records and writes and syncs everything else (roots, ref records)" (`wal/mod.rs:19-21`). `log_durable` syncs (`:123-127`), and `install_root` syncs (`per_op.rs:257-268`). So SC4 needs **no new code**, only a test: a no-wal mount, a registry change and a `root commit` through ctl, a crash with no `flush_wal`, then a scan. [VERIFIED: code read; the test is not yet written]
- **Failed WAL.** After a failed append, every registry change is refused with `"registry change refused: an earlier write-log append failed; nothing is durable until the next commit"` (`store.rs:1671-1675`). Online this text reaches the user through the reply. An online `root commit` is the way back.

## Flagged decisions (the code makes them unsafe or wrong as written)

Each flag names the decision, the evidence, and a recommended fix. The planner adopts the fix or escalates it. All are reversible, so the owner rule "decide and report" applies, except where noted.

**F1. `root create` fails online during every GC.** Decision: "[Which commands go online] all of them"; SC3: "they return while a GC runs".
- Evidence: `run_create` writes a new empty-tree commit with a scratch store (`roots.rs:513-516`), then `put_ref` (`:519`). The target is new, so it is not `named`, and `s0.active` gives `GcRunning` (`store.rs:1587`, `1619-1621`). The command returns, but with an error.
- Fix (recommended): a "fresh target" variant of protocol C:
  1. read `s0 = cs.gc_state()` **before** the scratch commit writes its objects;
  2. publish under `commit_lock` only if `gc_state() == s0`;
  3. retry once with a new `s0` when it changed.

  This is safe in both cases. If a GC was active at `s0` and is still the same run (same `begun`), every object of the new commit was put after its `gc_begin*`, and a put (also a dedup hit, `chunk-store/src/lib.rs:1913-1917` `inner.touch(id)`) goes to the touched set, so the GC keeps it. If no GC was active and none began, the next GC's capture (taken after `commit_cut`, which needs `commit_lock`) sees the ref.
- Prove it with a forced interleaving test (park the GC in the mark and in the sweep), like the 32-02 hook tests.
- Fallback if the planner does not want a new protocol: document that `root create` during a GC is refused with the `GcRunning` text, and let the GC test use `clone` for the "new ref" case. [ASSUMED: soundness argument not yet tested]

**F2. "stopped at unmount before the final commit" cannot be done in `Started::stop`.**
- Evidence: the final commit runs in `fs.shutdown()` → `test_destroy` from the FUSE `destroy` callback. After it, the WAL is shut down and the pack is sealed (`filesystem.rs:3829-3836`, `5815-5826`). `Started::stop` runs later (`mount.rs:1223`).
- Fix: keep the ctl thread handle and its `StopSignal` in the file system, as the flusher's are (`flusher_thread`, `filesystem.rs:1349`; `stop_flusher`, `:3800-3815`). `shutdown()` stops and joins it after it sets `shut_down` and before `gate_shared()`. `Started::stop` also stops and joins it (the crash path has no `shutdown`), before `drop(fs)`, `finish_temp` and the lock drops.
- Bound: the join waits for the one request in flight. That is one commit or one registry change; a raw-hash `pin add` verify walk can take minutes, and it delays the unmount by that much. Document it.
- Server rule: check `fs.is_shut_down()` before it claims a request. An online `root commit` uses the `commit_unless_shut_down` form, and `Ok(None)` gives the reply "the mount is shutting down; its final commit holds the writes".

**F3. "No change: write nothing" is only true when nothing changed at all, and `has_uncommitted_changes()` is not a safe "nothing changed" test on a mount.**
- Evidence 1: when the tree is equal but `changes` moved (for example a file created and then removed), `finish_inner` still installs a root record and deletes the older segments (`store.rs:1388-1391`, `1474-1495`).
- Evidence 2: a write to an open handle does not bump `changes`. `write_in_cell` (`filesystem.rs:3424` and on) appends to the stream in RAM and only *reads* the inode (`self.meta.get_inode`, the one `self.meta.` call in `:3424-3640`). `changes` moves only when the content is stamped (`stamp_content` → `modify_inode`, `store.rs:936`) at a flush, a release or an overlay switch (`filesystem.rs:2719`, `3123`, `4364`). So after a commit, more writes to a file that is still open leave `has_uncommitted_changes()` false. A real cut would still fold the streamed prefix into the manifest (`commit_cut_begin`, `filesystem.rs:4141-4155`). The commit timer skips in this state today (`commit_timer.rs:111-113`), so this is not new, but `root commit` promises "the current state now". [VERIFIED for `write_in_cell`; ASSUMED that no other step of the write path bumps `changes`]
- Fix online: take the no-write fast path (reply `head_commit()`, no commit call) only when `!has_uncommitted_changes()` **and** no open handle has written since its last flush (a new small accessor on the file system, for example `has_open_writes()` over the cells). In every other case, run the cut (`commit_now`). An equal tree then gives no commit object and the same head hash (CMT-02 behaviour), but one root record is still written. Say this in `docs/user/roots.md`.
- Tests: (a) nothing changed: `segment_listing` is the same before and after; (b) a cancelled change: no new commit object, same hash; (c) an open handle written after a commit: `root commit` gives a new hash whose tree holds the bytes.
- Fix offline: never call `Offline::finish` when nothing changes. `finish` always commits when the log is empty (`roots.rs:379-382`), and even `open_offline` makes a new segment file (`roots.rs:363`). So offline `root commit` with no log and no `--snapshot` must not open the store at all (Pattern 2). Offline has no open handles, so the scan alone decides.

**F4. `-m` needs a per-commit carrier.**
- Evidence: `message: None` at `store.rs:1402`. A store-level "next message" slot would be eaten by the next `begin_commit`, which can be the timer's or the GC start's (`filesystem.rs:2465`).
- Fix: `PreparedCommit.message` (Q1).
- Race to document: if the timer commits the changes just before the ctl commit, the ctl commit sees no change. `-m` is then not stored, and the reply is the timer's commit hash (decision "No change ... also with -m"). Print a note when `-m` was given and no commit was made (wording: discretion).

**F5. `--snapshot` online: the returned hash can stop being "named" before the tag is put.**
- Evidence: "after the commit returns, make a tag". Between the reply of the commit and `put_ref(tag)`, a timer or GC-start commit can move the owner ref. The old hash is then not named, and `put_ref` runs a full `verify_closure` walk (`store.rs:1623`), or gives `GcRunning` during a GC.
- Fix: run the commit and the tag `put_ref` in the same ctl handler, right after each other. The window is then microseconds and the outcome stays correct (verify or `GcRunning`). Optional, stronger: add the tag to the commit's own registry copy before the `RootUpdate` (`store.rs:1415-1435`). That is more code in `finish_inner`; not recommended for this phase.

**F6. "mount heartbeat or `mount.lock` names a live mount": neither can name a live mount.**
- Evidence:
  - no mount heartbeat exists (Q4);
  - `mount.lock` is empty, and a crash leaves it;
  - with a crash leftover `mount.lock` and an offline `gc` running, the decision rule would send a request that no server takes;
  - the client's per-poll check "the store lock is still held" stays true while the offline command runs, and each probe costs 250 ms (`store_lock_held` with `LOCK_RETRY`).
- Fix (refinement, recommended): the server takes an **exclusive flock on `ctl/server.lock`** when it starts and holds it for its life. The client rules:
  1. `lock_offline` OK: run offline;
  2. busy, and `ctl/server.lock` is held (one `try_lock_shared`, no retry): send the request;
  3. busy, and no server: the store-in-use message, with the new wording (F11).
- Each poll probes the server lock, not the store lock. A server that stopped (unmount, crash) releases it at once, also on `kill -9` (the kernel drops flocks), and the client stops with the request file name.
- This honours "the existence of `mount.lock` alone never decides". It replaces "heartbeat" with a flock heartbeat. The planner may still require `mount.lock` as a second condition, but it adds nothing.

**F7. ro_compat mounts cannot host the server.** Decision: "started only on a writable or read-only mount".
- Evidence: a ro_compat mount must write nothing (`mount.rs:220-224`; test `ro_compat_mount_writes_nothing`). `ctl/`, `server.lock` and the reply files are writes.
- Fix: read "read-only mount" as the Phase 34 tag or pin mount (exclusive lock, `mount.lock`, writable store). Start no server on a ro_compat mount. There, `root list` and `pin list` keep reading the segments with no lock (as today). A change gets the existing in-use text, extended to name a read-only mount when `lock_read_mount` would work (shared holder). This needs the owner's OK if the read is wrong.

**F8. `list` must not take the offline store lock.** Decision: "it tries the offline store lock first" for all commands.
- Evidence: `root list` and `pin list` take no lock today, by design (`roots.rs:4-7`, `cli.rs:331`: "Takes no lock: it runs while a mount holds the store"). `lock_offline` would make a concurrent mount start fail "in use", and it adds 250 ms when a mount runs.
- Fix: `list` probes the server lock first. If held, online; else read the segments with no lock (today's code). No behaviour change offline.

**F9. Online `root delete --gc`.**
- Evidence: offline `--gc` runs `gc_on_open_store` on the open store (`roots.rs:779-787`). On the mount, that would run a second GC beside the GC thread (`ChunkStore.gc` serializes them, so the ctl thread would wait for a whole GC).
- Fix: the server does the delete only. The client then calls `online_gc::request_gc(store)` (the existing `gc.request` path) and prints `GC: <line>` as offline. The owner-delete and `--gc` rules that read `log_is_empty` do not apply online: the mounted owner is held, so it is refused as mounted.

**F10. Expiry notes go to the daemon's stderr.**
- Evidence: `run_pass` prints each note with `eprintln!` (`expiry.rs:71-75`, `78-83`, `96`, `106`, `111`). The locked "messages of Phase 33 stay" means the user sees them.
- Fix: collect the notes in `PassReport` (a `notes: Vec<String>`). The offline path prints them as today, and the server returns them in the reply. The client prints them on stderr before the output. The mount start keeps printing them.

**F11. Texts that Phase 35 makes false** (each plan fixes its own):
- `roots.rs:444`: "changes on a mounted store come in a later release";
- the `cli.rs` help "The store must not be mounted" at `:284`, `318`, `349`, `372`, `390`, `414`, `457`, `493`;
- `docs/user/roots.md:435-439`, `475`, `574`, `692`, `807`.

Also made false by a ctl thread on tag and pin mounts:
- the `start` doc at `mount.rs:681-682` ("A tag or a pin: ... no write log and no thread");
- `docs/user/roots.md:95` ("starts no flusher, no online GC and no commit timer"): add the ctl thread;
- the unit test `a_tag_mount_starts_no_thread` (`mount.rs:1868-1897`). It asserts `t2 == t0` over the whole store tree, so `ctl/` and `ctl/server.lock` made by a tag mount fail it. The test must leave `ctl/` out of the compare, and assert the ctl thread runs.

33-REVIEW IN-10 (substring match on "is in use", `roots.rs:440-450`): the online/offline helper should match on the lock result, not on text.

**F12. Online `root set`/`unset` of the mounted ref races with commits.**
- Evidence: `decide` copies the entry (`roots.rs:554`). `put_ref` refuses the owner ref unless `entry.target == head` (`store.rs:1588-1590`). A timer commit between `decide` and `put_ref` moves the head, and the change fails with `OwnerRef`.
- Fix: a `DictMetadataStore::update_ref(id, f: FnOnce(&mut RefEntry) -> Result<..>)` that reads the current entry under `commit_lock`, applies `f`, validates and logs. Or, in the ctl handler, re-read and re-apply once on `OwnerRef`. The first is cleaner. [ASSUMED: low-rate race, not reproduced]

**F13. A promoted temp ref is deleted at a clean unmount.**
- Evidence: `remove_temp` checks the shutdown, the commit, the log and that the head owner and commit match. It never checks that the ref is still `RefKind::Temp` (`mount_target.rs:469-497`). Online `root set <mounted temp> kind branch` (allowed by `run_set`, `roots.rs:575-587`) would then be followed by "temp branch removed" and the loss of the promoted branch.
- Fix: `remove_temp` keeps the ref (a new end, "promoted while mounted": the head stays with it, and no switch is needed) when `state.registry.get(temp).kind != Temp`. Or the server refuses to promote the mounted temp ref. Recommended: the check in `remove_temp` (two lines plus a test). Phase 34 research said a live promote "comes with the spool" (`34-RESEARCH.md:186`).

**F14. Online `root create` must not share the mount's `StoreIo`.**
- Evidence: the scratch commit calls `StoreIo::begin_commit_sync`, which **takes** the kept put error and zeroes the unsynced count (`store_io.rs:268-275`: `if let Some(e) = self.failed.take() { return Err(e); }`). On the mount's shared `StoreIo`, a put error of a FUSE request would be reported to the scratch commit, and the mount's next commit would install a root over a failed put.
- Fix: the scratch store gets its own `StoreIo::new(store, Arc::clone(&cs))` over the same `ChunkStore` (the tests do this, `mount_roots_tests.rs:85-91`).

**F15. Offline `root commit --json` with a recovery prints a non-JSON line.**
- Evidence: `recover_pending_log` prints `Replayed ...` on stdout (`mount_target.rs:234`).
- Fix: let the caller choose the stream (return the line, and the mount prints it), and print it on stderr for `root commit`. Or include it in the JSON reply as `replayed`.

**F16. RAM-only bytes of open files are not in the commit.**
- Evidence: `commit_cut_begin` logs overlay extents and pending writes again *after* the cut; they are not hashed into this commit (`filesystem.rs:4153-4160` comment).
- "Commits the current state now" is true for closed files and for streamed prefixes, not for unflushed overlay bytes of files still open. The timer has the same rule. Document it in `roots.md`; no code change. [VERIFIED: comment text read; behaviour inferred]

## Standard Stack

No new crate. Everything is in the workspace already. [VERIFIED: `Cargo.toml:25`, `39`; `crates/slicefs-cli/Cargo.toml:36-37`]

| Library / item | Version | Purpose | Why |
|----------------|---------|---------|-----|
| `serde` (derive) | workspace `1` | `Serialize`/`Deserialize` of the request and reply | already used for every `--json` output |
| `serde_json` | workspace `1` | the spool file bodies | as `--json` |
| `std::fs::File::try_lock` / `try_lock_shared` | std (rustc 1.95 nightly here) | server flock, store lock probe | already used by `StoreLock` and `RootLock` |
| `metadata::registry::RefId::new_v7` | in-repo | request IDs (`registry.rs:75-82`) | the owner decision "UUIDv7 hand-written, no new crate" |
| `crate::content::random_bytes::<10>()` | in-repo (`content.rs:124-128`) | the random part of the ID | reads `/dev/urandom` |
| `crate::stop::StopSignal` | in-repo | stop and join the ctl thread | used by the timer and the GC thread |
| `std::os::unix::fs::DirBuilderExt::mode(0o700)` | std | `ctl/` mode | no crate |

**Installation:** none.

## Package Legitimacy Audit

No external package is added in this phase. `RefId::new_v7` and `content::random_bytes` exist in the repo (VERIFIED by Read). No registry lookup is needed.

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| (none) | — | — | — | — | — | — |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## Architecture Patterns

### System Architecture Diagram

```
 user: slicefs root|pin <cmd> <store> ...                       (client process)
   |
   v
 parse args (clap) --> validate (selector syntax, name rules, MAX_MESSAGE, TTL)
   |
   v
 mode(store):  list? --(server.lock held?)--yes--> ONLINE
   |            other: lock_offline(store) --ok--> OFFLINE (keep lock)
   |                                        --busy--> server.lock held? --yes--> ONLINE
   |                                                                    --no--> "in use" error
   v
 OFFLINE: [root commit] recover_pending_log? -> decide -> (write? open_offline -> act -> finish)
          [others]      with_offline_store(decide, act)
   |
 ONLINE:  write ctl/<id>.req.tmp -> rename ctl/<id>.req
          poll 200 ms: ctl/<id>.res ?  -- and server.lock still held? --no--> "mount ended; request ctl/<id>.req"
   |                                                      ^
   |              (mount daemon)                          |
   |  ctl thread: poll 200 ms -> list *.req (UUID names only, sorted)
   |     -> shut down? reply "shutting down"
   |     -> rename .req -> .running (claim)
   |     -> read JSON (size cap) -> dispatch:
   |          list         -> meta.registry() copy
   |          commit       -> commit_now(fs, gate, msg) [gate excl. for the cut only; commit_lock; syncs]
   |                          (+ snapshot tag put_ref)
   |          create/set/unset/clone/delete/pin add/rm
   |                       -> read-only mount? refuse
   |                       -> expiry pass on fs.meta() (notes collected)
   |                       -> decide(View from RAM) -> act(Ctx{fs.meta(), own StoreIo for scratch})
   |                          -> put_ref/del_ref [commit_lock, one fsync]
   |     -> write .res.tmp -> rename .res -> remove .running
   v
 client: read .res, remove it -> print notes (stderr) -> print output with the offline printer -> exit code
```

### Recommended Project Structure

```
crates/slicefs-cli/src/
├── ctl.rs            # NEW: spool names, Request/Reply serde types, client send+wait, server thread, stale cleanup, server.lock
├── roots.rs          # decide/act split per command; Ctx; print functions reused by ctl client; offline root commit driver
├── pins.rs           # same split for pin add/rm
├── expiry.rs         # PassReport gains notes (F10)
├── commit_timer.rs   # commit_now(fs, gate, message) -> CommitOutcome
├── filesystem.rs     # commit_cut_begin_with(message); ctl thread handle + stop in shutdown() (F2)
├── mount.rs          # start(): ctl/ cleanup, server lock, spawn ctl (after root lock); Started::stop joins it
├── mount_target.rs   # recover_pending_log: message + line routing (F15); remove_temp kind check (F13)
└── cli.rs            # RootCmd::Commit { store, target: Option, message: -m, snapshot, name requires snapshot }
crates/metadata/src/
└── store.rs          # PreparedCommit.message, begin_commit_with, CommitOutcome; update_ref (F12); fresh-target put (F1)
crates/slicefs-cli/tests/
├── root_commit_tests.rs   # NEW: offline + online root commit, -m, --snapshot, durability, no-wal
└── ctl_spool_tests.rs     # NEW: protocol, every command online, read-only, GC-held, stale files, server gone
```

### Pattern 1: One commit function with a message and its own result

**What:** `begin_commit_with(message)` → `PreparedCommit { message, .. }` → `finish_inner` uses it and returns `CommitOutcome`.
**When to use:** online `root commit` (through `commit_timer::commit_now`), offline `root commit` with a recovery (through `recover_pending_log` with a message), the offline `--snapshot` path.
**Example (sketch, names are discretion):**

```rust
// store.rs (sketch). The values `message: None` and `commit_lock` are quoted from store.rs:1402 and :1251.
pub fn begin_commit_with(&self, message: Option<String>) -> Result<PreparedCommit<'_>, MetaError> { /* body of begin_commit; set p.message */ }
pub fn begin_commit(&self) -> Result<PreparedCommit<'_>, MetaError> { self.begin_commit_with(None) }
// in finish_inner, the Commit literal:
//     message: p.message.take().filter(|m| !m.is_empty()),
// and return CommitOutcome { root: root_digest, commit: commit_key, created: commit_time.is_some() }

// commit_timer.rs (sketch): the body of `commit` with the cut made by commit_cut_begin_with(message)
pub fn commit_now(fs: &SliceFsFilesystem, gate: &RwLock<()>, message: Option<String>) -> Result<Option<CommitOutcome>, MetaError>;
```

### Pattern 2: Offline `root commit` driver (writes nothing when nothing changes)

```
require_store; header::check(Want::Write); lock = lock_offline(store) (or Online, Pattern 4)
check -m length <= MAX_MESSAGE; check --name rules (before any write)
state = scan_store
if !state.log.is_empty():
    owner = state.head.owner
    recover_pending_log(store, &lock, &state, &RecoverOpts{ hash: None, wal_config: NoWal or PerOp,
        meta_cache_size: NODE_CACHE_BYTES, zstd_level: <recorded/default>, dirty: &DirtyConfig::default(), header },
        message if selected ref == owner)          // F4, F15
    state = scan_store again
entry = resolve(<ref> or default branch); kind in {Branch, Temp} else refuse (tag/pin text)
hash = entry.target                                  // after recovery, the owner's target is the replay commit
if --snapshot or gc::ended_ref_exists(&state, now):  // gc.rs:166-173 is the pure test of "the pass has work"
    with an open store: expiry pass, put_ref(tag at hash), finish
print hash (and tag id)
```

`ended_ref_exists` already exists (`gc.rs:166-173`, private `fn` at `:170`). Reuse it (make it `pub(crate)`) so that a `root commit` with nothing to do opens nothing. Pick `RecoverOpts.zstd_level` the way the mount does (the CLI default of `--zstd-level`). [ASSUMED: the mount default is the right level for a replay outside a mount]

### Pattern 3: Shared decide/act over a context

```rust
// roots.rs (sketch)
pub(crate) struct Ctx<'a> { pub meta: &'a DictMetadataStore, pub io: &'a Arc<Mutex<StoreIo>>, pub node_id: [u8; 16], pub store: &'a Path }
// Offline::ctx(&self, store) -> Ctx ; server builds Ctx from fs.meta(), fs.meta().io(), node_id read at server start
#[derive(Serialize, Deserialize)] enum Op { Create{name}, Set{sel,key,value}, Unset{sel,key}, Clone{source,name,kind}, Delete{sel,force}, Commit{sel,message,snapshot,name}, PinAdd{..}, PinRm{sel}, List{kind}, PinList }
#[derive(Serialize, Deserialize)] enum Reply { Created{id,target}, PropChanged{..}, Deleted{..}, Committed{commit,tag}, Pinned{..}, Removed{..}, Registry{checkpoint_hex} }
fn run(op: Op, mode: Mode) -> Result<(Reply, Vec<String> /*notes*/), String>  // offline: with_offline_store; online: ctl::send
fn print(reply: &Reply, json: bool) -> Result<(), Box<dyn Error>>                 // the existing print code, moved
```

For `list` online, the reply carries the registry. Send the checkpoint bytes (`Registry::encode_checkpoint`, used at `mount_target.rs:265`, `store.rs:1477`) as hex, and decode them on the client with `Registry::decode_checkpoint` (`registry.rs:750`: `pub fn decode_checkpoint(bytes: &[u8]) -> Result<Registry, RegistryError>`). Then `print_refs` runs on the client and computes `mounted` with `RootLock::is_held` (cross-process flock).

### Pattern 4: Spool protocol with a flock liveness signal

- Directory `ctl/` made at mount start with mode 0700 (`DirBuilderExt::mode`). If it exists with another mode or owner, set 0700, or refuse the mount (discretion).
- Probe rules for `server.lock`. The client opens the **existing** file only (`File::open`; a missing file means no server) and never creates it. It tries `try_lock_shared` once, with no retry, and drops it at once. A successful probe holds the lock for a moment. So the **server** takes its exclusive lock with the same 250 ms retry as `try_store_lock` (`header.rs:759-772`), or a mount start can fail on a passing `root list` (F8 makes every list probe).
- Server start order (inside `start()`, after the root lock):
  1. remove every entry in `ctl/` except `server.lock` (stale `.req`, `.running`, `.res`, `.tmp`);
  2. take the exclusive flock on `ctl/server.lock` (hold it in the server state);
  3. spawn the thread.

  A client sends only after it saw step 2, so step 1 never removes a live request.
- Names: the server only takes entries named `<RefId Display>.req` that `RefId::parse` accepts. Ignore everything else, and never follow a symlink: check `symlink_metadata().is_file()`. Cap the body size (for example 1 MiB; a message is at most 64 KiB).
- Claim: `rename(<id>.req, <id>.running)`. The rename is the claim: one server, so one claim.
- Reply: write `<id>.res.tmp`, rename it to `<id>.res`, remove `.running`. Sync is not needed (a reply is not durable state).
- Client:
  1. `id = RefId::new_v7(now_ms, random_bytes::<10>())`;
  2. write `<id>.req.tmp`, rename it to `.req`;
  3. every 200 ms: read `.res` → remove it → done. Else, if `server.lock` is free (one `try_lock_shared`, no retry), stop with an error that names `ctl/<id>.req` and says the request may or may not have run (`root list` shows the outcome).
- JSON: `{"schema":1,"id":...,"op":{...}}` and `{"schema":1,"id":...,"ok":{...},"notes":[...]}` / `{"schema":1,"id":...,"error":"...","notes":[...]}`. The server refuses an unknown schema with an error reply.

### Anti-Patterns to Avoid

- **Reuse `gc.request`:** a one-slot channel, not atomic, a stale request runs later (P9). Keep it for GC only.
- **Decide liveness by `mount.lock.exists()`:** a crash leaves it (P10, `gc.rs:182` is the bad example).
- **Run a GC in the ctl thread** (`delete --gc` online): the thread then waits for a whole GC (F9).
- **Read `head_commit()` after the commit to get "my" hash:** a timer commit can land in between (F4).
- **A store-level "next commit message" slot:** the timer or the GC start eats it (F4).
- **Print from the server:** the text goes to the daemon log; return it in the reply (F10).
- **Open the offline store for a no-op `root commit`:** it writes a segment and a root record (F3).

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| UUIDv7 | a new generator or the `uuid` crate | `RefId::new_v7(ms, random_bytes::<10>()?)` (`registry.rs:75`) | owner decision; already tested |
| Durable registry change | own fsync code | `put_ref` / `del_ref` → `log_durable` | synced under every `--wal`, refuses after a failed append |
| The commit | a second head-move path | `commit_cut_begin_with` + `finish_commit` via `commit_now` | one function for objects, sync, record, sync (PITFALLS integration row "Commit path") |
| Expiry | a second pass | `expiry::run_pass(fs.meta(), ...)` | one `now`, high-water guard, skips owner, default and held refs |
| Crash-log replay | a new replay | `recover_pending_log` | Phase 34, tested in the crash matrix |
| Liveness | a timestamp heartbeat file | a flock on `ctl/server.lock` | the kernel releases it on `kill -9`; no clock |
| GC safety of new targets | ad hoc retries | protocol C (`put_ref`), plus the fresh-target variant (F1) | proved in Phase 32 with forced interleavings |
| JSON | hand-made strings | `serde_json` with derived types | escaping, schema field |

**Key insight:** every hard part (sync order, GC races, replay, expiry) is already built and tested. The phase is a transport plus two small changes in the commit path. Every new path that bypasses `put_ref`, `finish_inner` or `run_pass` loses guarantees that Phases 31-34 proved.

## Runtime State Inventory

Not a rename or migration phase. The phase adds runtime state:
- `<store>/ctl/` with `server.lock` and spool files: created at mount start, cleaned at the next start.
- Stale files after a crash: removed at the next mount start (locked decision). No data migration, no OS registration, no secrets, no build artifacts.

## Common Pitfalls

### Pitfall 1: A ctl request served during shutdown
**What goes wrong:** a request runs after `test_destroy` closed the WAL and sealed the pack, or a `root commit` races the final commit.
**Why:** the final commit is in FUSE `destroy`, before `Started::stop` (F2).
**How to avoid:** stop and join the ctl thread in `shutdown()` before the final commit; check `is_shut_down()` per request; use `commit_unless_shut_down` semantics.
**Warning signs:** the join of the ctl thread only in `Started::stop`.

### Pitfall 2: The durability test proves nothing
**What goes wrong:** the test calls `crash()` (which calls `flush_wal()`), so the records reach disk anyway.
**How to avoid:** after the reply, `stop()` with no `shutdown` and no `flush_wal`; then scan; assert the head commit is the replied hash and the file content is in it; `commit_interval_secs: 0`. Run it under `--wal-strategy flush-on-fsync`. Under per-op and no-wal every record has already reached the kernel, so an in-process stop loses nothing and the test passes even with a missing sync.
**What the in-process test does not prove:** loss of the page cache (a power loss). Only the `sync_all` calls (`store.rs:1459-1469`, `per_op.rs:266`, `buffered.rs:280`) cover that, and they are proved by code reading, not by a test. The Docker `kill -9` rounds of Phase 36 (OPS-02) cover a daemon crash on a real kernel.

### Pitfall 3: Message lost to a timer commit
**What goes wrong:** `-m` is given, but the timer committed the changes first; no commit object carries the message.
**How to avoid:** carry the message in `PreparedCommit`; print a note when no commit was made; document it.

### Pitfall 4: GC-held test with the wrong command
**What goes wrong:** the "request while a GC holds its locks" test uses `root create` and gets `GcRunning`; or it uses `clone` and hides F1.
**How to avoid:** run every command against a GC parked in the mark and in the sweep; assert each returns within a bound (for example 5 s); assert the exact outcome per command (`GcRunning` is the expected result for `pin add <raw hash>`).

### Pitfall 5: Stale request removed while live
**What goes wrong:** the start cleanup removes a request that a client wrote after it saw the server lock.
**How to avoid:** clean up before you take `server.lock`; a client sends only when the lock is held.

### Pitfall 6: Client polls the store lock
**What goes wrong:** each `store_lock_held` probe costs 250 ms when held, and it takes the lock for a moment when free (a mount start then fails "in use").
**How to avoid:** poll the server lock with one `try_lock_shared`, no retry (F6).

### Pitfall 7: Online texts differ from offline texts
**What goes wrong:** the server formats its own output, or loses the expiry notes.
**How to avoid:** the server returns typed replies and notes; the client prints with the offline functions; a test runs each command offline and online and compares stdout (IDs and hashes masked).

### Pitfall 8: Scratch commit on the mount's `StoreIo`
**What goes wrong:** `root create` online takes the mount's kept put error (F14).
**How to avoid:** a separate `StoreIo::new(store, cs)` for the scratch store.

### Pitfall 9: A promoted temp ref removed at unmount
See F13. **How to avoid:** a kind check in `remove_temp`, with a test: temp mount → online `root set <temp> kind branch` → clean unmount → the ref is a branch and still there.

### Pitfall 10: `--json` broken by `Replayed`
See F15.

### Pitfall 11: No-flock file systems
**What goes wrong:** `lock_offline` returns a no-op lock, and the command runs offline next to a live mount. The server lock is also a no-op.
**How to avoid:** this is not new in Phase 35 (P10 asked for a documented behaviour). Recommended: when the store lock is a no-op (`_dir: None`) and `mount.lock` exists, refuse changes with a clear text. Document it in `limits.md`. Low priority: owner call (Open Question 4).

## Code Examples

### The no-change rule that the online commit inherits

```rust
// Source: crates/metadata/src/store.rs:1392-1409 (read this session)
let (owner, commit_key, commit_time) = {
    let r = self.refs.lock();
    match r.head {
        Some((c, t)) if t == root_digest => (r.owner, c, None),
        head => {
            let commit = Commit {
                tree: root_digest,
                parents: head.map(|(c, _)| c).into_iter().collect(),
                time: self.now_secs(),
                node: r.node_id,
                message: None,
            };
            // ...
```

### Holding a real GC in a test

```rust
// Sketch. gc_online_paced is pub (filesystem.rs:2516); GcPacer is chunk_store::GcPacer (lib.rs:441-443).
struct Park { parked: std::sync::mpsc::Sender<()>, go: std::sync::Mutex<std::sync::mpsc::Receiver<()>> , once: std::sync::atomic::AtomicBool }
impl chunk_store::GcPacer for Park {
    fn at_safe_point(&self) {
        if !self.once.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let _ = self.parked.send(());
            let _ = self.go.lock().unwrap().recv();
        }
    }
}
// thread A: fs.gc_online_paced(false, &stop, &park, &chunk_store::NoPacer)   // parks in the mark
// main: wait for `parked`; assert fs.content().gc_state().active; run each ctl client call; assert each returns; send `go`; join A
```

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| `gc.request` one-slot file | per-request `ctl/<uuidv7>.*` spool | this phase | `gc.request` stays for GC only |
| "mounted?" by `mount.lock` | flock (store lock, root locks; now the server lock) | Phases 33-35 | `gc.rs:182` is the last `mount.lock` decider (P10, out of scope) |
| Root and pin commands refused on a mounted store | served by the mount | this phase | the texts listed in F11 change |

**Deprecated/outdated:** the text "changes on a mounted store come in a later release" (`roots.rs:444`, `roots.md:439`).

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | The fresh-target protocol (read `gc_state` before the scratch puts, publish if unchanged) is safe for exact and partitioned GCs | F1 | a new ref could lose objects in a GC; the forced-interleaving test must prove it, else fall back to the `GcRunning` refusal |
| A2 | An in-process `lock_offline` conflicts with the mount's store lock in the same process (flock per open file description, as `RootLock::is_held` already relies on) | Q6 | in-process client tests would go offline; then test through the binary |
| A4 | Offline replay in `root commit` should use the mount's default `--zstd-level` and `DirtyConfig::default()` | Pattern 2 | replayed data compressed differently from a mount replay (harmless) |
| A5 | The F12 `OwnerRef` race is real but rare | F12 | spurious error on `root set <mounted>` under a busy timer |
| A6 | No step of the write path other than the stamp at a flush, a release or a switch bumps `changes` (checked for `write_in_cell` only) | F3 | if some step does bump it, the extra `has_open_writes()` check is harmless; if the check is left out, `root commit` can reply "no change" while an open file holds streamed bytes |
| A7 | "read-only mount" in the decision means a tag or pin mount, not a ro_compat mount | F7 | if the owner wants a server on ro_compat mounts, the no-write promise of ro_compat changes (one-way: owner call) |

## Open Questions

1. **F1: `root create` during a GC.**
   - What we know: it fails with `GcRunning` today on a mount.
   - What's unclear: whether the owner accepts "refused during a GC" for `create`.
   - Recommendation: implement the fresh-target variant with forced-interleaving tests (plan 35-07). Fall back to the documented refusal if the test cannot prove it.
2. **F6/F8: the liveness signal.**
   - What we know: no heartbeat exists, and `mount.lock` cannot decide.
   - Recommendation: `ctl/server.lock` flock. List commands probe it before any store lock. This refines the locked text, so report it.
3. **F7: ro_compat mounts.**
   - Recommendation: no server there (it would write to a store that must not change). Report it to the owner.
4. **No-flock file systems** (Pitfall 11): keep the current behaviour and document it, or refuse when `mount.lock` exists? Recommendation: document only (no users affected; owner rule "no work before needed").
5. **`-m` on an offline commit whose log belongs to another ref.** The replay commit goes to the log owner with no message, and the selected ref has no change. Recommendation: no message stored; print a note (consistent with "No change ... also with -m").
6. **Online promote of the mounted temp ref** (F13): allow it with the `remove_temp` kind check (recommended), or refuse it?

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| cargo / rustc | build, tests | ✓ | cargo 1.95.0-nightly, rustc 1.95.0-nightly (2026-02-10) | — |
| Docker (OrbStack) | `run.sh test`, `run.sh roots-smoke` (live Linux FUSE) | ✓ | server 29.8.2 | — |
| `jq` in the container | `roots-smoke.sh` | ✓ (used by the Phase 34 script) | — | — |
| FUSE on the macOS host | — | not used (never mount on the host) | — | in-process `start()` |

**Missing dependencies with no fallback:** none.

## Validation Architecture

### Test Framework

| Property | Value |
|----------|-------|
| Framework | Rust libtest; `tempfile`; in-process mounts through `slicefs_cli::mount::start` / `Started::stop` (no FUSE on the host); binary tests through `env!("CARGO_BIN_EXE_slicefs")`; Docker `roots-smoke.sh` for the live Linux mount |
| Config file | none (workspace `Cargo.toml`, `.cargo/config.toml`) |
| Shell setup | `export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"`; `</dev/null` on each command |
| Quick run command | `timeout 480 cargo test -p slicefs-cli --test root_commit_tests </dev/null` (and `--test ctl_spool_tests`, `--lib ctl`, `--lib commit_timer`, `-p metadata --lib store`) |
| Full suite command | `bash -c 'scripts/safety/clippy.sh; cargo test --workspace'` in the background with `EXIT=` lines in `target/35-NN-gate-*.log`; Docker `scripts/docker-linux-test/run.sh test` in 35-04 and 35-08, `run.sh roots-smoke` in 35-08 |
| Crash method | durability: `stop()` with no `shutdown` and **no** `flush_wal`; crash with a log: `crash()` as in Phase 34 |
| Clean unmount | `started.fs.shutdown()` then `started.stop()` |

### Phase Requirements → Test Map

| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| ROOT-06 / SC1 | offline `root commit` with no log prints the target and writes nothing (segment listing equal) | integration | `cargo test -p slicefs-cli --test root_commit_tests offline_no_change_writes_nothing` | ❌ Wave 0 |
| ROOT-06 / SC1 | `-m` stored (`root log` shows it); over `MAX_MESSAGE` refused before any write; empty = none | integration | `... --test root_commit_tests message_` | ❌ |
| ROOT-06 / SC1 | tag and pin refused; default branch when `<ref>` is left out | integration | `... --test root_commit_tests kinds_` | ❌ |
| ROOT-06 / SC2 | crash with writes on B, then offline `root commit B` prints a hash whose tree holds the writes | integration | `... --test root_commit_tests replays_then_commits` | ❌ |
| ROOT-06 / SC2 | log owner A, `root commit B`: A replayed and committed, B's target printed | integration | `... --test root_commit_tests log_of_another_ref` | ❌ |
| ROOT-06 / SC1 | `--snapshot [--name N]`: a tag at the returned hash (also with no change); `--name` alone refused by clap | integration | `... --test root_commit_tests snapshot_` | ❌ |
| ROOT-06 / SC1 | online commit: reply, stop with no shutdown and no `flush_wal`, scan: head = reply, file in tree; run under `flush-on-fsync` (the one mode where an unflushed record is really lost at stop, 34-REVIEW WR-01) and under per-op | integration | `... --test root_commit_tests online_commit_is_durable_at_reply` | ❌ |
| ROOT-06 / SC1 | online no change: no segment change; cancelled change: same hash, no new commit object; open handle written after a commit: new hash holds the bytes | integration | `... --test root_commit_tests online_no_change` | ❌ |
| LIVE-01 / SC3 | every command online (`create/list/set/unset/clone/delete/commit`, `pin add/list/rm`) gives the same stdout as offline (IDs masked) | integration | `... --test ctl_spool_tests same_output_online_and_offline` | ❌ |
| LIVE-01 / SC3 | stale `.req`/`.running`/`.res`/`.tmp` removed at mount start; a request written before the server lock is never served | integration | `... --test ctl_spool_tests stale_files_removed_at_start` | ❌ |
| LIVE-01 / SC3 | requests return while a GC is parked in the mark and in the sweep | integration | `... --test ctl_spool_tests requests_return_while_gc_holds` | ❌ |
| LIVE-01 | protocol: bad names ignored, symlink ignored, body cap, unknown schema refused, two clients | unit | `cargo test -p slicefs-cli --lib ctl` | ❌ |
| LIVE-01 | server gone (stop with no shutdown): the client stops with a message naming `ctl/<id>.req` | integration | `... --test ctl_spool_tests client_stops_when_server_is_gone` | ❌ |
| LIVE-01 | shutdown: a request after `shutdown()` gets "shutting down"; the ctl thread joined before the final commit | integration | `... --test ctl_spool_tests no_request_after_shutdown` | ❌ |
| LIVE-02 / SC4 | offline when free; online when mounted; in-use text when an offline command holds the lock (no server) | integration | `... --test ctl_spool_tests mode_` | ❌ |
| LIVE-02 / SC4 | tag mount: changes refused with the read-only text; list works; `root commit` of the tag refused | integration | `... --test ctl_spool_tests read_only_mount_` | ❌ |
| LIVE-02 / SC4 | no-wal mount: `root create` and `root commit` via ctl, crash with no `flush_wal`, both survive | integration | `... --test ctl_spool_tests no_wal_` | ❌ |
| F13 | temp mount, online promote, clean unmount: the branch stays (plan 35-05) | integration | `... --test temp_branch_tests promoted_while_mounted_stays` | ❌ |
| F12 | online `root set <mounted> name x` while the timer commits: no `OwnerRef` error | integration | `... --test ctl_spool_tests set_of_mounted_ref_during_commits` | ❌ |
| SC3 live | Linux kernel mount: live `root commit -m`, `root create`, list, log | smoke (Docker) | `scripts/docker-linux-test/run.sh roots-smoke` | ✅ script exists, needs a new block |

### Sampling Rate

- **Per task commit:** the quick command of the task, each its own call under 600 s.
- **Per plan (one plan per wave):** clippy plus `cargo test --workspace` in the background.
- **Phase gate:** the 35-08 gate (workspace, Docker `test`, `roots-smoke`) green before `/gsd-verify-work`.

### Wave 0 Gaps

- [ ] `crates/slicefs-cli/tests/root_commit_tests.rs`: offline and online `root commit` (copy the helpers `seeded`, `scan`, `head`, `segment_listing`, `file_in`, `write_file`).
- [ ] `crates/slicefs-cli/tests/ctl_spool_tests.rs`: the online matrix, GC-held, mode choice, read-only, no-wal.
- [ ] Unit tests in `crates/slicefs-cli/src/ctl.rs`.
- [ ] A `Park` pacer helper (in the test file or `tests/common/mod.rs`).
- No framework install needed.

## Security Domain

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | local only; the file mode is the gate |
| V3 Session Management | no | — |
| V4 Access Control | yes | `ctl/` mode 0700, made by the mount user; the server ignores entries that are not regular files; optional owner check (`metadata().uid() == geteuid()`) |
| V5 Input Validation | yes | the server re-validates everything (selectors, names, `MAX_MESSAGE`, TTL, property limits) with the same functions as offline; body size cap; serde with a schema field |
| V6 Cryptography | no | random part of the IDs from `/dev/urandom` (`content::random_bytes`); not a secret |
| V12 Files | yes | spool names only from `RefId` parse (no user text in paths; PITFALLS security row "Files named by UUID only"); `symlink_metadata` check; atomic renames |

### Known Threat Patterns for a local file spool

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Another local user drops a request (delete a ref) | Elevation / Tampering | `ctl/` 0700; refuse entries not owned by the daemon's uid |
| Path traversal by a crafted name | Tampering | accept only names that `RefId::parse` accepts, plus a fixed suffix |
| Symlink planted as `.req` or `.res` | Tampering | `symlink_metadata().is_file()`; write replies through `.tmp` and rename in `ctl/` only |
| Huge request file | DoS | body cap (for example 1 MiB) before the read |
| Flood of requests | DoS | one thread, sequential; each request bounded (Q2) |
| Stale request runs after a restart | Tampering (P9) | start cleanup before the server lock (Pattern 4) |
| A reply read by the wrong client | Information disclosure | per-request UUIDv7 name; the client removes its own `.res` |

## Proposed plan split (8 plans, serial, each mergeable alone with its doc update)

| Plan | Content | Reqs | Docs it updates |
|------|---------|------|-----------------|
| 35-01 | Commit core and offline `root commit` (tracer). `PreparedCommit.message`, `begin_commit_with`, `CommitOutcome`; `RootCmd::Commit` (`-m`); offline driver (Pattern 2) with recovery plus message (F15 routing); no-change writes nothing; kind refusals; `MAX_MESSAGE` check; `--json` | ROOT-06 SC1, SC2 (offline) | `roots.md` new "root commit" section; `write-log.md` (replay by `root commit`) |
| 35-02 | `--snapshot [--name N]` (offline), clap `requires`, output with the tag ID; `pub(crate) ended_ref_exists` reuse | ROOT-06 SC1 | `roots.md` |
| 35-03 | `ctl.rs` protocol and server (tracer for LIVE-01): `ctl/` 0700, cleanup then `server.lock` then spawn (after the root lock, Q5 comment), stop in `shutdown()` and `Started::stop` (F2); mode helper (F6, F8); `root list` and `pin list` online; client wait and server-gone error; unit tests; update `a_tag_mount_starts_no_thread` and the `start` doc (F11) | LIVE-01, LIVE-02 (mode) | `roots.md` "On a mounted store" and line 95; `docs/design/write-log.md` or a short ctl section; `cli.rs` help for list |
| 35-04 | Online `root commit` (+ `--snapshot` online, F5): `commit_timer::commit_now`; shutdown reply; other-ref reply; tag-mount refusal; durability test (no `flush_wal`); no-wal test | ROOT-06 SC1, SC3; LIVE-02 SC4 | `roots.md` (online commit, F3 and F16 notes); `limits.md` if a wait bound is stated |
| 35-05 | Decide/act refactor over `Ctx` (Pattern 3); online `create/set/unset/clone`; expiry notes in the reply (F10); scratch `StoreIo` (F14); `update_ref` (F12); the `remove_temp` kind check (F13), in the same plan as online `set`, because online `root set <temp> kind branch` ships here; read-only refusal text; new in-use text (F11, IN-10) | LIVE-01, LIVE-02 | `roots.md` (texts at 435-439, 541-574 "Keep a temporary branch", 272-337 "At the unmount"), `cli.rs` help |
| 35-06 | Online `root delete` (held-ref refusal; `--gc` through `request_gc`, F9) and `pin add/rm` | LIVE-01 | `roots.md` (692, 807, 475), `cli.rs` help |
| 35-07 | GC concurrency: `Park` pacer tests (mark and sweep) for every command; fresh-target protocol for `root create` (F1) or its documented refusal; record each named wait (Q2) | LIVE-01 SC3 | `docs/design` registry or GC section on the waits; `roots.md` (create during GC) |
| 35-08 | Docker `roots-smoke.sh` live block (commit with `-m`, create, list, log); full docs sweep (every quoted text grepped against `crates/`), README if it lists commands | SC3 live | `roots.md`, README |

Order notes:
- 35-01 and 35-02 need no spool and can merge first.
- 35-03 must come before 35-04 to 35-07.
- 35-07 can move before 35-05 if the planner wants F1 decided first.
- Each plan ends with clippy plus the workspace tests. 35-04 and 35-08 also run Docker `test`.

## Sources

### Primary (HIGH confidence; code read this session)
- `crates/metadata/src/store.rs`: 175-181, 243-343, 410-450, 543, 694-714, 1160-1166, 1249-1519, 1527-1533, 1535-1790, 2145-2149
- `crates/metadata/src/commit.rs`: 39-47, 52-62, 77-83, 102-125
- `crates/metadata/src/wal/mod.rs`: 1-30, 80-160, 442-466; `wal/per_op.rs`: 250-305; `wal/buffered.rs` (grep: 191, 212, 262, 280)
- `crates/metadata/src/segment/mod.rs`: 90-115, 236-271; `crates/metadata/src/mount_lock.rs`: 1-50; `crates/metadata/src/registry.rs`: 75-82, 183-190; `crates/metadata/src/store_io.rs`: 264-293; `crates/metadata/src/gc/mod.rs`: 295-340
- `crates/chunk-store/src/lib.rs`: 434-450, 1104-1115, 1895-1935, 2278-2445, 2564-2620, 2740-2752; `docs/design/chunk-store.md`: 812-814, 1497-1504
- `crates/slicefs-cli/src/commit_timer.rs` (all), `online_gc.rs` (all), `filesystem.rs`: 1168-1170, 1340-1360, 1606, 1673-1680, 1982-2004, 2380-2610, 3800-3850, 4115-4200, 5790-5830
- `crates/slicefs-cli/src/mount.rs`: 1-160, 220-345, 557-591, 595-1234; `mount_target.rs`: 1-275, 440-500; `roots.rs`: 1-950; `pins.rs` (all); `expiry.rs` (all); `header.rs`: 725-815; `gc.rs`: 150-200; `cli.rs`: 312-520
- `crates/slicefs-cli/tests/mount_roots_tests.rs`: 1-200; `scripts/docker-linux-test/roots-smoke.sh` (all); `run.sh`: 10, 41-44
- `.planning/phases/34-*/34-REVIEW.md`, `34-REVIEW-FIX.md`, `34-VALIDATION.md` (format); `33-REVIEW.md` IN-09, IN-10; `.planning/research/SUMMARY.md` D17, D18, Phase 5/6; `PITFALLS.md` P9, P10, P21, P28, integration gotchas, security rows

### Secondary (MEDIUM confidence)
- Flock semantics per open file description (Linux `flock(2)`; BSD `flock`), relied on by existing in-process tests (A2)

### Tertiary (LOW confidence)
- None used.

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH (no new crate; all items read in the repo)
- Architecture: MEDIUM-HIGH (code paths verified; the spool design is new but follows D17 and the existing GC request pattern)
- Pitfalls and flags: HIGH for the evidence; MEDIUM for the fixes (F1 needs its proof test; F12 not reproduced)

**Research date:** 2026-12-01
**Valid until:** 2026-12-31 (code of this branch; re-check the line numbers in `mount.rs`, `store.rs` and `roots.rs` if another phase lands first)
