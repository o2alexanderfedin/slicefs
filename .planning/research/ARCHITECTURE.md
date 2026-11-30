# Architecture Research

**Domain:** Deduplicating FUSE file system (Rust) - milestone v2.4 "Commits and refs" (#86, #88-#91)
**Researched:** 2026-11-29
**Confidence:** HIGH for what the code does today (read directly, function names given, line numbers left out on purpose). MEDIUM for the new design (it is a proposal that follows from the code; nothing is built). LOW for two items marked "decision" (node ID place, CLI shape of `mount <hash> --temp`).

This file replaces the v2.2 version. It covers only what v2.4 adds. Paths are relative to the repository root. No web research was used: this is code research.

## The short answer

v2.4 adds one thing to the store: a **registry of refs** that lives in the metadata segments, and one thing to the chunk store: **commit objects**. Everything else (commands, mount, GC, live operations) is a consumer of those two.

Five decisions drive the rest. Each follows from a fact in the code.

| # | Decision | Why (fact in the code) |
|---|----------|------------------------|
| D1 | The registry checkpoint is **inside the `RootUpdate` record**, as one CRC-framed record. Small live changes are separate `RefPut` / `RefDel` records. | Every commit (`finish_inner` -> `WalStrategy::install_root` -> `write_root_segment`), `rotate_wal`, `commit_root`, `write_switch_segment` and `run_snapshot_delete` writes a new first segment and **deletes all older segments**. A record lives only if every seed carries it. A seed written at its final name can be torn; one record is all-or-nothing, a seed of several records is not. |
| D2 | Every registry change takes **`commit_lock`** (the `PreparedCommit._serial` lock), appends its record, then changes the in-memory registry. The seed is built in `finish_inner`, not in `begin_commit`. | Today `begin_commit` copies the snapshot list at the cut and `install_root` deletes the old segments later. A record appended around the cut is lost. `commit_root` already shows the pattern (it takes `commit_lock` before it logs). |
| D3 | `RootUpdate` gets the **owner ref ID** and the **head commit** of the mounted ref. The write log belongs to that owner. | The log is "the `Op` records after the last `RootUpdate`" (`scan_store_with_log`); it names no root. After a crash on A, a `mount --root B` would replay A's requests on B's tree. |
| D4 | A ref's target has a stored **target kind** (commit, root record, file value). The GC mark gets `meta_roots` and `file_roots` from `Registry::gc_roots`, which does **not** follow parents. The mark functions in `crates/metadata/src/gc/mod.rs` keep their signatures. | A key tag is the hash id, not the object kind. `mark` already takes `meta_roots` (root records) and `file_roots` (file values) separately. |
| D5 | Live operations use a **new request spool and a new thread**, not the `gc.request` slot and not the GC thread. `gc.request` stays as it is. | The GC thread takes a request only between GC runs (minutes on a large store), the slot has one request at a time, and the result is one text line. |

## System overview: today and after v2.4

```
TODAY                                         v2.4 (new = N, changed = C)
-----                                         ---------------------------
segments/segment-N.seg                        segments/segment-N.seg
  RootUpdate{root}                              RootUpdate{owner, commit, root,        C
  SnapshotRecord{version,root,..}  (x many)                registry checkpoint}
  Cut / Op ...                                  RefPut{ref} / RefDel{id}               N (live changes)
                                                Cut / Op ...                           (unchanged)
                                              (SnapshotRecord removed: tags are refs)

chunk store (packs/)                          chunk store (packs/)
  root record (197 B, put_node)                 root record (197 B)                    (unchanged)
  prolly nodes, manifests, chunks               commit object (put_node, ~150 B)       N
                                                prolly nodes, manifests, chunks

mount.lock, store lock (flock)                mount.lock, store lock (flock)
gc.request/.running/.result/.active           gc.* (unchanged)
                                              ctl/<uuidv7>.req/.running/.res           N
                                              roots/<ref-id>.lock (flock, per root)    N

DictMetadataStore                             DictMetadataStore
  last_root                                     last_commit, owner                     C
  snapshots_by_version/_by_name                 registry: Mutex<Registry>              C (replaces both)
  commit_lock, begin/finish_commit              same, seed built from registry         C
```

One mount still serves one ref. Several mounts of one store are #92 and out of scope.

### Component responsibilities

| Component | State | Responsibility | New / modified |
|-----------|-------|----------------|----------------|
| `crates/metadata/src/commit.rs` | - | `Commit {tree_root, parents, time_ms, node_id, message}`, `encode`/`decode`, `write_commit` through `NodeWriter::put_node`, `read_commit`. The commit key is the hash of the encoded bytes. | **New** |
| `crates/metadata/src/registry.rs` | in RAM | `RefId` (UUIDv7, 16 bytes), `RefKind {Branch, Tag, Pin, Temp}`, `TargetKind {Commit, Root, File}`, `RefEntry`, `Registry` (resolve by ID / unique prefix / unique name, apply a record, build a checkpoint, `gc_roots`, `expire`). | **New** |
| `crates/metadata/src/segment/mod.rs` | files | New record types, the replay (`scan_store_with_log`, `load_store_from_segments`) returns a `StoreState` (base, registry, log). `SegmentEntry`, `RecordType`, `payload_bytes`, `parse_*`. | **Modified** (`SnapshotRecord` removed) |
| `crates/metadata/src/segment/reader.rs` | files | Parse the new types. It skips unknown types today (`None => continue`), so the format number must change (owner decision 9). | **Modified** |
| `crates/metadata/src/segment/switch.rs` | files | `write_switch_segment(dir, root, snapshots)` becomes `(dir, base, registry)`. New `append_registry_segment` (offline writer of one record, see "Crash safety"). | **Modified** + 1 new fn |
| `crates/metadata/src/segment/compaction.rs` | files | `compact_segment` matches `SegmentEntry` exhaustively: it will not compile until the new variants are added. It runs only from `spawn_background_gc`, which never fires (`orphan_count` is 1, the threshold 1000). Keep it dormant or delete it; do not turn it on (its output ids are `id + 100_000` and would sort after newer segments). | **Modified** (compile fix) |
| `crates/metadata/src/wal/mod.rs`, `wal/per_op.rs` | files | `WalEntry` variants, `wal_entry_to_segment`, seeds of `rotate`, `install_root`. A registry record must be synced and its failure returned (`log_wal_entry` swallows errors today). | **Modified** |
| `crates/metadata/src/store.rs` | RAM | Drop `snapshots_by_version`, `snapshots_by_name`, `create_snapshot`, `list_snapshots`, `find_snapshot`, `snapshot_roots`, `set_snapshots`, `PreparedCommit.snapshots`. Add the registry, `owner`, `last_commit`. `finish_inner` writes the commit object and the seed. `commit_root` becomes `switch_base`. | **Modified** |
| `crates/metadata/src/gc/mod.rs`, `gc/background.rs` | - | Mark functions unchanged. `background.rs` calls `snapshot_roots()`: switch to `gc_roots`. | **Modified** (small) |
| `crates/metadata/src/rehash/mod.rs` | - | `RootSet {current, snapshots}` becomes the list of ref targets. A commit carries keys, so rehash must rewrite it (see "Rehash"). | **Modified** (medium) |
| `crates/slicefs-cli/src/header.rs` | FORMAT | `FORMAT_NUMBER` 8 -> 9 and its message; node ID line (owner decision 2). | **Modified** |
| `crates/slicefs-cli/src/seed.rs` | - | New store: empty tree or seeded tree, commit object, default branch, node ID, `RootUpdate` with checkpoint. | **Modified** |
| `crates/slicefs-cli/src/mount.rs` | - | `load_store_with`, `start`, `StartArgs`: resolve `--root`, recover, switch base, take the root lock, tag mounts. `snapshot_ref` goes away. | **Modified** (large) |
| `crates/slicefs-cli/src/cli.rs` | - | `Root {create,list,set,unset,clone,delete,commit}` and `Pin {add,list,rm}` subcommands; `Mount --root`, temp mount; `Snapshot` group removed. | **Modified** |
| `crates/slicefs-cli/src/root.rs`, `pin.rs` | - | The offline implementation of each command and the request builder for a mounted store. | **New** (replaces `snapshot.rs`) |
| `crates/slicefs-cli/src/ctl.rs` | spool dir | Client (write request, wait for result) and daemon thread (execute, write result). | **New** |
| `crates/slicefs-cli/src/filesystem.rs` | RAM | `commit_cut_finish` returns the commit key too; `gc_start_with` takes roots from the registry; the destroy path (`test_destroy`) makes the `--auto-snapshot` tag and removes an ephemeral temp ref. | **Modified** |
| `crates/slicefs-cli/src/gc.rs`, `scrub.rs`, `stats.rs`, `oplog.rs` | - | Every collector of roots changes (see "Every place that collects roots"). `oplog::replay_log` needs only the new `scan` return type. | **Modified** |
| `docs/design/registry.md` (new), `docs/design/store-format.md`, `docs/design/write-log.md`, `docs/user/*` | - | Record layouts, rules below, format 9, command pages. | **New / modified** |

## Data model

### Commit object

One value written with `NodeWriter::put_node` (as the root record is), so it is a file value in the chunk store and dedups by content.

```
magic "SLCM" | version u8 | tree_root key (33) | n_parents u8 | parents (33 each)
| time_ms u64 | node_id (16) | msg_len u32 | msg
```

- `tree_root` is the key of the existing root record (197 bytes, `root_rec`). `DictMetadataStore::load_from_root` is unchanged and still takes the tree root.
- The parent is the previous head. It is **weak**: GC never follows it. `root list` must show a parent whose object is gone.
- Every commit (timer, unmount, `root commit`, replay recovery) writes a commit object. It costs one small `put_node` per commit, and it gives every branch head one global ID. If a commit has no change since the last one, write nothing and return the head (#91). The timer already commits only when `has_uncommitted_changes()`.

### Ref entry and registry records

```
RefEntry { id: RefId(16), kind, target: ObjectKey(33), target_kind,
           created_at: u64, expires_at: Option<u64>, ephemeral: bool,
           default: bool, props: BTreeMap<String,String> }
```

| Record | Type byte | Payload | Written by |
|--------|-----------|---------|------------|
| `RootUpdate` (changed) | 0x02 | `owner (16) + commit (33) + root (33) + n_refs u32 + RefEntry*` | `finish_inner` seed, `switch_base`, `seed`, offline rewrite, rehash switch |
| `RefPut` | 0x05 | one `RefEntry` (full record; last one for an ID wins) | live and offline registry changes |
| `RefDel` | 0x06 | `id (16)` | delete, expiry, ephemeral cleanup |
| `SnapshotRecord` | 0x03 | removed | - |

- The owner's `target` in the checkpoint equals the `commit` field. The only way a branch head moves is a `RootUpdate` of that branch. Tags and pins never move; `root set` changes `props` only (`RefPut`).
- Replay (`StoreState`): `RootUpdate` sets the base **and replaces the registry** with its checkpoint; later `RefPut` / `RefDel` apply in order. A torn `RootUpdate` is ignored by the CRC rule of `SegmentReader`, so the older segments (still on disk, because they are removed only after the new segment is synced) give the old and consistent state.
- `WriteLogRecords::next` must skip `RefPut` / `RefDel` the way it skips `SnapshotRecord` (it errors on a `RootUpdate` inside the log span). The pass-1 `match` in `scan_store_with_log` and `load_store_from_segments` must handle both. Put the replay in one function; today the two loaders duplicate it.
- Default root: a `default` flag set by `seed` only. `mount` without `--root` takes it. No command changes it in v2.4. (`root delete` of it needs `--force`, as "the last root".)
- Ref names are not unique. A name lookup that matches two refs fails with "ambiguous"; the ID always works (#88).

## Patterns to follow

### Pattern 1: registry change = `commit_lock`, append, then memory

**What:** every registry mutation (live) is

```
let _serial = self.commit_lock.lock();     // same lock as PreparedCommit._serial
self.log_registry(&record)?;               // WalStrategy::log_mutation + sync, ERROR RETURNED
self.registry.lock().apply(&record);       // short leaf lock, no I/O
```

and `finish_inner` copies the registry for the seed while it still holds `_serial`, after the root nodes are synced.

**Why it is safe:** a record before the cut is in memory before the seed is copied; a record after the cut goes to the segment after the root segment, which `remove_segments_before(cut.root_id)` does not delete. Today `create_snapshot` appends first and inserts into the maps later, and `begin_commit` copies at the cut: a gap. The snapshot case hides it because `create_snapshot` calls `commit()` first; a live `root create` from a thread cannot rely on that.

**Trade-off:** a registry change waits for a commit in `finish_commit` (seconds on a large store). That is fine for control operations. Lock order stays: commit gate, then `commit_lock`. A registry change never takes the gate.

**Also:** `log_wal_entry` swallows errors (`note_wal_failure`). A registry change must return them, and must fail while `wal_fail_seq != wal_fail_cleared` (records after a failed append cannot be read). Check each strategy: `PerOpWal::log_mutation` syncs non-`Op` records; `buffered.rs` strategies must be checked, else call `flush_and_sync` after the append.

### Pattern 2: objects durable first, one record last

Every command that makes a ref writes (and syncs) its objects first, then one record:

- `root create`: empty tree nodes + root record + commit object (`ChunkStore::sync`), then one `RefPut`.
- `root clone`, `pin add`, tag: read and check the target, then one `RefPut`.
- `root delete`, expiry: one `RefDel`.

A crash between leaves unreferenced objects (GC frees them) and no ref. This is the "either no new root or a full one" rule of #88.

### Pattern 3: offline writer appends a new segment, it does not rotate

`snapshot delete` uses `wal.rotate(&seed)`, which writes a segment that starts with `RootUpdate`. With a write log pending (a crashed mount) that **destroys the log**: older segments go, and a new `RootUpdate` becomes the base. That is why `run_snapshot_delete` refuses today. For v2.4: an offline command appends **one record in a new segment** (`append_registry_segment`: create `segment-<max+1>.seg`, write, sync, sync the directory). The new segment has no `Cut` record and no `Op`, so `scan_store_with_log` keeps the log and `WriteLogRecords` skips the record. Offline commands then need no "mount and unmount once" step, except for the owner ref (see "Which root a mount serves").

### Pattern 4: GC roots come from the registry, resolved at start

`Registry::gc_roots(now, &mut impl NodeRead) -> Result<GcRoots{meta_roots, file_roots}>`:

- skip refs with `expires_at <= now`;
- target kind `Commit`: `read_commit` (a read; counts as touched while a GC runs), push the commit key to `file_roots`, push `tree_root` to `meta_roots`; never read parents;
- `Root`: `meta_roots`; `File`: `file_roots`;
- a commit object that is missing fails the call with the ref ID and name, so the GC stops before it sweeps (today's rule: "Fails if a reachable object is missing").

`OnlineGc::new(cs, meta_roots, file_roots)` and `live_objects_exact*` need no change.

### Pattern 5: one request spool for live operations

See "Request file" below.

## Data flow

### Which root a mount serves

```
mount --store S [--root X | --temp <commit>]
  1. header::check, lock_write_mount (store lock), acquire_mount_lock      (as today)
  2. state = scan_store_with_log(segments)       -> base{owner,commit,root}, registry, log
  3. target = X ? registry.resolve(X) : the default ref
       tag / pin(commit)  -> read-only mount (the code of today's snapshot mount)
       branch             -> writable
       --temp <hash>      -> new Temp ref {ephemeral, TTL}, target = that commit; writable
  4. if log is not empty and state.owner != target:
         recover(owner): load owner tree, replay_log, commit (new commit, new RootUpdate), stop
       (a clean log needs no recovery)
  5. if state.owner != target: switch_base(target)
         = RootUpdate{owner=target, commit, root, registry} through rotate  (before any Op is logged)
  6. root lock: flock roots/<target-id>.lock (try); refuse "mounted by another process"
  7. load_from_root(commit.tree_root); set_wal; replay_log; commit if applied      (as today)
```

Why steps 4 and 5: the first `Op` of a mount for B goes into a new segment that holds no `RootUpdate`. If the last base is still A's, a crash replays B's requests on A's tree. A read-only tag mount logs nothing, so it needs neither step (as today's snapshot mount: `writable` is false).

Recovery (step 4) is the work `start()` already does after the load: `replay_log` then `commit`. Put it in one helper (`recover_pending_log`) so `mount` and, if wanted, offline commands call the same code. The recovery commit parent is the owner's head; the result is a normal commit on the owner branch.

Temp refs: `Temp` has `ephemeral` and a default TTL (recommended 24 h), so a crash that skips the unmount cleanup is bounded. At mount start, after recovery, remove every `ephemeral` ref that is not the mount target (`RefDel`). Replay of a crashed scratch mount's log before it is deleted is optional; recommended: replay, because `fsync`ed data must not be dropped by a rule nobody asked for, and the cost is the same code path. (Decision, see below.)

`mount.lock` stays an empty dirty-marker. "Is a root mounted" must not read it (it survives a crash). Use the flock `roots/<id>.lock` for the answer, and `header::store_lock_held` for the store. `root list` shows the mounted flag from the root lock and the `owner` of the last `RootUpdate`. This is the "write lock per root" of the issue; with one mount per store it is redundant with the store lock today, and #92 will make it the real lock.

### Commit

```
timer / unmount / ctl "commit" / gc_start / recovery
  commit gate (exclusive) -> commit_cut_begin -> meta.begin_commit (cut)         [unchanged]
  commit_cut_finish -> meta.finish_commit:
     apply map trees, put root record                                            [unchanged]
     NEW: write_commit{tree_root, parents=[last_commit], time, node_id, msg} -> commit key
     begin_put_sync, chunk store sync, pre_root_sync                             [unchanged]
     NEW seed = RootUpdate{owner, commit, root, registry copied now with owner.target = commit}
     wal.install_root(cut, seed)                                                 [new seed content]
     last_root, last_commit = ..                                                 [last_commit is new]
```

`finish_commit` returns the tree root key today and `MetadataStore::commit()` in `slicefs-traits` returns it. Keep the trait as it is; add `last_commit()` and a `CommitOutcome {commit, root}` for callers that need the commit (`root commit`, `--snapshot`, GC start, tests).

`root commit --snapshot [--name]`: commit, then one `RefPut` (tag, target = the returned commit key). Two steps; a crash between leaves the commit and no tag, which is harmless. Use the returned key, not "the current head", so a timer commit in between cannot change the target.

### Registry records and where they go

| Change | Offline (store unmounted) | Mounted (daemon, through ctl) |
|--------|---------------------------|-------------------------------|
| create, clone, tag, pin add, set, unset | objects synced, then `append_registry_segment(RefPut)` | objects synced, then Pattern 1 |
| delete, pin rm, expiry | `append_registry_segment(RefDel)` | Pattern 1 with `RefDel` |
| commit | not offline (a pending log is recovered by `mount` or `recover_pending_log`) | the commit path above |
| default branch at store creation | `seed.rs`: segment 1 = `RootUpdate` with checkpoint | - |

A live `RefDel` stays in the current segment until the next commit seed. The seed omits the ref and replaces the registry as a whole, so the delete cannot be undone by older segments, even if `remove_segments_before` stops half way (it removes in directory order).

### GC roots

```
registry (all refs, not expired) -> Registry::gc_roots -> meta_roots + file_roots
mounted state: gc_start_with commits (commit_cut), the new head is already in the registry
open files: file_roots from streaming states and overlay bases                     [unchanged]
```

Order inside `gc_start_with`: `gc_begin_full` first (the chunk store now keeps every object put or read), then the open-file roots and `commit_cut`, then `Registry::gc_roots`. Registry changes hold `commit_lock`, and the registry copy for GC is taken while it is held or after `commit_cut`; the reasoning:

- A ref created before the copy is in the copy: its closure is marked.
- A ref created after the copy was checked (read) after `gc_begin_full`: the read put the commit object in the touched set. A clone that only copies a head from an existing ref is covered because the source was in the copy.
- A delete after the copy only keeps garbage one more GC.

So **every command that creates a ref from a hash must read the target under `commit_lock`**. That is also where the closure check goes:

**Closure check (new, needed).** Commits have weak parents, and a GC that is stopped half way (`dead_left`, crash during a sweep) can leave a commit object whose tree is partly gone. `pin add <hash>`, `mount --temp <hash>` and `clone <hash>` could then create a ref whose closure is broken, and every later GC fails at the mark and sweeps nothing. Before the record is written, walk the closure once with the mark walk (`for_each_referenced` plus `for_each_file_object`, a sink that only checks existence; bounded memory). It costs one mark of one root. A ref made from another ref (clone of a branch or tag) skips it: the source is a GC root and its closure is complete. For all refs, the cheap check (`read_commit`, the root record, `check_tree_fields`) always runs.

**What a pin can point to.** `dir_data` is one global map keyed by directory inode and name; the metadata has no object for "a directory subtree". So v2.4 pins can be: a commit, a root record, or a file value (a file manifest, as `content_keys` returns). A directory-subtree pin needs a new object type (a mini tree built from a subtree); put it in the "later" list and say so in `pin add --help`. `pin add` finds the kind by reading the object (the commit magic, the 197-byte root record length, else a file value) and stores `target_kind`.

**Expiry.** `expires_at` is absolute (UTC seconds). `gc_roots` skips an expired ref even before it is removed. The removal (`RefDel`) is done by the daemon before each online GC, and by offline `gc_report` before its mark. A clock that jumps back keeps refs longer; forward drops them early. State that in `docs/user`.

### Every place that collects roots

| Place | Today | v2.4 |
|-------|-------|------|
| `gc.rs::gc_report` | `load_store_from_segments`, root + snapshots | `StoreState.registry.gc_roots` |
| `filesystem.rs::gc_start_with` | `commit_cut` root + `meta.snapshot_roots()` | registry roots, after `commit_cut` |
| `store.rs::snapshot_roots`, `gc/background.rs` | current + snapshots | replaced by `gc_roots` (background GC is dormant) |
| `scrub.rs` (the `roots` vector, `RootLabel {root:"snapshot", version}`, `path_pass`, the "live" tree reload at step 4) | live + snapshot labels | every ref, label by kind and name or ID prefix; the live tree is the owner's head |
| `stats.rs` (`build_snapshot_stats`, `snapshot_count`, the live tree reload) | live + snapshots | ref counts by kind; live tree = owner's head or the default ref |
| `rehash.rs` and `rehash/mod.rs` (`RootSet`, `write_switch_segment`) | current + snapshots | every ref target; see below |
| `seed.rs` | writes the first `RootUpdate` | writes commit, default branch, checkpoint |
| `oplog.rs::replay_log`, `mount.rs::load_store_read_only_with` | `scan_store_with_log` 3-tuple | `StoreState` |
| `snapshot.rs` | create/list/switch/delete | deleted; replaced by `root.rs` |

Tests that name snapshots (`snapshot_switch_gc_tests.rs`, the CI step `run.sh snapshot-delete`, `crates/metadata/tests/segment_*`) are rewritten, not patched.

### Rehash

`slicefs rehash` rewrites every live value under another hash and switches the roots atomically (`write_switch_segment`: temp name, sync, rename). v2.4 changes what "roots" are:

- Each ref target is translated through the same `KeyMap`: a root record as today; a commit by decoding it, translating `tree_root` and the parents that are in the map, encoding it again (new key); a file value by the byte copy.
- A weak parent that is not in the map (it was not live) cannot be translated. Keep the old key as it is. It is a dangling reference by design; the tag of the key still names its old hash. `root list` already must tolerate it.
- The switch segment holds one `RootUpdate` with the new owner commit and the whole new checkpoint, so the switch stays one atomic record. `write_switch_segment` changes its signature; its tests in `segment/switch.rs` change with it.
- Rehash refuses a store with a pending log (as today), and takes the offline lock.

### Request file (live operations)

Today: `slicefs gc` writes `gc.request`; the GC thread renames it to `gc.running` between GC runs, writes `gc.result`, heartbeat in `gc.active`; one slot, one text line, no handler in a read-only mount. Keep it for GC.

New `ctl/` spool, served by a **new thread** `slicefs-ctl` (spawned in `mount::start` next to the commit timer, writable mounts only, joined in `Started::stop` before the commit timer):

```
client  : write ctl/<uuidv7>.req.tmp (one JSON line {"op":"root.create","args":{..}}), rename to .req
daemon  : poll (200 ms, StopSignal::wait), take ctl/*.req in name order (UUIDv7 = time order),
          rename to .running, run, write <id>.res.tmp (JSON {"ok":..,"out":..,"err":..}), rename to .res,
          remove .running
client  : wait for .res; pickup timeout like gc (heartbeat ctl.active while a command runs); remove .res
startup : daemon removes stale ctl/* (a dead daemon's leftovers)
```

- Per-request names remove the single-slot race of `gc.request` (two clients overwrite each other today).
- Results carry data (a new ID, a commit hash, a list), not one line.
- A command runs on the ctl thread, so it never waits for a GC. `commit` calls `commit_timer::timed_commit(fs, gate)`, the same path as the timer, so "two commits at once" is the existing `commit_lock` serialization (#91 acceptance). `clone --commit` commits first on the same thread.
- `root list` and `pin list` do **not** need the daemon: read the segments (as `snapshot list` and `stats` do today). Retry on `NotFound`, because a commit deletes old segments while the reader lists them.
- Read-only mount: no ctl thread. The client sees the store lock held and no running ctl (no heartbeat) and says "read-only mount: change refused".
- The client chooses its path like `gc_report`: `mount.lock` present -> spool, else offline with `lock_offline`. A stale `mount.lock` after a crash gives a 10 s timeout with "is the daemon alive" (as `gc` does). Better, and cheap: test `header::store_lock_held` first; a free lock with a `mount.lock` file is a crash leftover, so run offline.
- #87 (the control channel) can replace the spool later; keep the op names and the JSON shape so only the transport changes.

## Crash safety of each registry change

| Change | Records, in order | Crash points | Result |
|--------|-------------------|--------------|--------|
| `seed` (new store) | header, packs, root record, commit object, `ChunkStore::close`, segment 1 `RootUpdate+checkpoint` | any before the segment is synced | no store content is visible without the header rule of `header.rs`; a store with no valid segment is "no committed state" as today |
| `root create` | empty tree + root record + commit object (synced), `RefPut` (synced, dir synced) | between | objects unreferenced, GC frees them; no ref |
| `root clone`, tag, `pin add` | read/closure check, `RefPut` | torn record | CRC drops the torn record; no ref |
| `root set` / `unset` | `RefPut` | torn | old props |
| `root delete`, pin rm, expiry | `RefDel` | torn / before | still present; present is safe (GC keeps more) and the command can run again. Success is reported after the sync. |
| commit (timer, `root commit`) | objects, commit object, sync, `RootUpdate{commit, registry}` in the root segment, old segments removed | torn root segment | old segments intact (removal is after the sync), old head, log replays on the old base; this is today's rule. Intact root segment: new head and new registry in one record. Partial removal of old segments: harmless, the checkpoint replaces the registry as a whole. |
| `root commit --snapshot` | commit (above), `RefPut(tag)` | between | commit without tag |
| base switch at mount (`switch_base`) | `RootUpdate{owner=target,...}` via `rotate`, which writes the new segment, syncs it and the directory, then removes older ones | torn | old base (and old log, which still belongs to the old owner); the recovery rule runs again |
| recovery of a pending log | replay, commit (above) | any | replay is idempotent on the old base until the new `RootUpdate` is durable |
| temp ref cleanup | `RefDel` | before it | the ref survives until the next mount start or TTL |

The tests to add: `crates/metadata/tests/segment_*` style torn-record tests for each new record (cut the file at each byte of the last record); a `kill -9` round of the existing `crash.yml` harness with registry commands in the mix (create, clone, delete, commit --snapshot while writing); a test for each "between" row using the `CommitFault` hooks (`BeforeRoot`, `BeforeSync`, ...) and a new fault point between the commit object and the seed.

## Recommended structure

```
crates/metadata/src/
  commit.rs            NEW   Commit, encode/decode, write_commit, read_commit
  registry.rs          NEW   RefId, RefKind, TargetKind, RefEntry, Registry (resolve, apply, checkpoint, gc_roots, expire)
  segment/mod.rs       MOD   RootUpdate v2, RefPut, RefDel, StoreState, one replay function
  segment/switch.rs    MOD   write_switch_segment(base, registry), append_registry_segment
  store.rs             MOD   registry field, finish_inner commit+seed, switch_base, ref_* methods
  snapshot.rs          DEL   SnapshotEntry (tags are refs)
crates/slicefs-cli/src/
  root.rs  pin.rs      NEW   offline implementations, request builders
  ctl.rs               NEW   spool client + daemon thread
  snapshot.rs          DEL
  mount.rs cli.rs seed.rs header.rs filesystem.rs gc.rs scrub.rs stats.rs rehash.rs   MOD
docs/design/registry.md                                                                NEW
```

Rationale: the registry is a metadata-crate type with no FUSE knowledge (it is tested without a mount); the CLI crate owns commands and the spool, as it owns `online_gc.rs` and `snapshot.rs` today.

## Anti-patterns

### Anti-pattern 1: registry records seeded by several records

**What people do:** `[RootUpdate, RefPut, RefPut, ...]` as the seed, like `[RootUpdate, SnapshotRecord, ...]` today.
**Why it is wrong:** the root segment is written at its final name, so it can be torn after `RootUpdate`. The head and the registry are then from two different commits.
**Instead:** one record, D1.

### Anti-pattern 2: using the commit timer or `begin_commit` as the registry's clock

**What people do:** copy the registry at `begin_commit` (as `snapshots: self.list_snapshots()` is copied today).
**Why it is wrong:** a change between the cut and the install is lost when the older segment is deleted.
**Instead:** D2, copy at `finish_inner` under `commit_lock`.

### Anti-pattern 3: rotating for an offline registry change

**What people do:** reuse `run_snapshot_delete` (`wal.rotate(&seed)`).
**Why it is wrong:** a pending write log is deleted with the old segments.
**Instead:** Pattern 3, one record in a new segment.

### Anti-pattern 4: deriving "mounted" from `mount.lock`

**Why it is wrong:** it stays after a crash by design (dirty marker).
**Instead:** the per-root flock and `store_lock_held`.

### Anti-pattern 5: running control commands on the GC thread

**Why it is wrong:** a GC runs for minutes; a `root commit` would wait for it and its pickup timeout (10 s) would fire.
**Instead:** `ctl` thread.

### Anti-pattern 6: following commit parents in the mark

**Why it is wrong:** history would never be freed. The issue says refs are the only retention.

## Scaling considerations

| Concern | Small (tens of refs) | Many refs (10k pins from a retention policy) | Note |
|---------|----------------------|----------------------------------------------|------|
| Checkpoint in every `RootUpdate` | negligible | about 100-150 B per ref: 1-1.5 MB written and synced at every commit (30 s) | The first thing to break. Fix when it hurts: the registry as a sixth prolly map with its root key in `RootUpdate` (content addressed, O(changes) per commit, and it syncs between nodes). Do not do it now: the owner placed the registry in the segments, and "no work before needed". |
| `gc_roots` | one `read_commit` per ref | 10k small reads before the mark | fine |
| Root walks | the mark walks every ref's tree; shared nodes come as repeated keys that the sorter dedups (`mark`) | same | the cost is the existing 33 bytes per key per root; many branches that are clones of each other repeat keys, so use `check_temp_space` as is |
| Segment count after many offline commands | a few | one segment per offline change until the next commit seed | negligible; a mount seed removes them |
| `Registry::resolve` by prefix | linear scan | linear on 10k entries is fine | keep a `BTreeMap<RefId,_>`: a UUIDv7 prefix is a range scan |

## Build order

Dependencies first. The rule: registry records and seeds first; GC from the registry before any command that can make a second ref (tags already make second refs, so phase 1 moves the existing collectors); live operations last.

```
P1 registry + commit objects + format 9 (tags replace snapshots, one branch)
 |
 +-> P2 GC hardening (pin kinds, closure check, expiry, race rules)
 |     |
 |     +-> P3 offline commands: root create/list/set/unset/clone/delete, pin add/list/rm
 |           |
 |           +-> P4 mount --root, temp mount, root lock, log owner, recovery, base switch
 |                 |
 |                 +-> P5 root commit (+ --snapshot), unmount/auto-tag paths
 |                       |
 |                       +-> P6 ctl spool: live operations on a mounted store
 +-> P7 rehash over refs (needs P1 and P2; can run beside P3-P5)
P8 docs, crash tests in CI, user pages (continuous; final pass last)
```

| Phase | Content | Needs | Done when |
|-------|---------|-------|-----------|
| **P1** | `commit.rs`, `registry.rs`; `RootUpdate` v2, `RefPut`, `RefDel`; `StoreState` and one replay; `finish_inner` writes the commit and the seed under Pattern 1; `seed.rs` makes the default branch; `FORMAT_NUMBER` 9; snapshot create/list/delete/switch and `mount --snapshot` re-implemented on tags (temporary thin wrappers, so existing tests stay green); all root collectors (table above) read the registry; `SnapshotRecord` and `snapshot_roots` removed | nothing | the existing suite passes on format 9; torn-record tests for each record; `kill -9` rounds pass; GC frees what only a deleted tag used |
| **P2** | `target_kind`, `Registry::gc_roots` for commit/root/file, closure check, expiry with `RefDel`, missing-commit error that names the ref, the touched-set rule for ref creation (read under `commit_lock`), GC start order; tests with a GC running while a ref is made and deleted (extend `gc_online_tests.rs`) | P1 | a clone, a pin and a delete interleaved with offline and online GC lose no object; a broken closure is refused at creation |
| **P3** | `root create / list / set / unset / clone / delete`, `pin add / list / rm` offline, with `append_registry_segment`; `RefId` prefix and name resolution with "ambiguous"; the `uuid` crate with `v7` (not in the workspace today; or 20 lines over `/dev/urandom`, which `seed --boundary-salt` already reads); refuse to delete the owner or (without `--force`) the last or default ref | P2 | #88, #90 acceptance without mount; `root clone` is O(1): the store grows by one record and no object |
| **P4** | `mount --root`, temp mount, per-root flock, `recover_pending_log`, `switch_base`, ephemeral cleanup, tag mount through the old snapshot-mount path; node ID in the header; `mount.lock` unchanged | P3 | create then `mount --root` gives an empty file system; crash on A then `mount --root B` loses A's fsynced data and puts none of it into B |
| **P5** | `root commit` offline (recover a pending log) and the shared commit function; `--snapshot`; `--auto-snapshot` makes a tag; destroy path deletes an ephemeral ref | P4 | #91 acceptance with a mount command line in tests (the live path comes in P6) |
| **P6** | `ctl.rs` and the thread; every command works on a mounted store; result JSON | P3, P5 | #88-#91 live acceptance: `root commit --snapshot` while files are open and written; two commits at once; delete of the mounted root fails with a clear message |
| **P7** | rehash of commits and pins; `write_switch_segment` signature | P1, P2 | `rehash_tests.rs` over a store with branches, tags, pins; the weak-parent rule is tested |
| **P8** | `docs/design/registry.md`, `store-format.md`, `write-log.md`, user pages (limits: refs, TTL clock, pins of subtrees not supported), CI steps for the new commands, soak with registry commands | all | the docs describe the code |

**Research flags** (for the roadmap):

- P1: deeper design review before code (the record layout, D1/D2, the exact lock rule, and the strategies in `wal/buffered.rs` that may not sync non-`Op` records). This phase carries the crash-safety risk of the milestone.
- P2: needs its own tests more than research; the interleavings in "GC roots" must become tests.
- P4: log owner and recovery; one spike is useful: how much of `start()` can be reused for `recover_pending_log` with no FUSE.
- P6: small design review of the spool (names, timeouts, stale files); the pattern exists in `online_gc.rs`.
- P3, P5, P7, P8: standard patterns.

## Decisions for the owner

| # | Decision | Recommendation | Reversible |
|---|----------|----------------|------------|
| 1 | Does every timer and unmount commit write a commit object? | Yes. One small object, one head ID, and the head must be a commit for `mount` to find the tree. | Yes |
| 2 | Where does the node ID live? No store has one today. | A `node <uuid>` line in `FORMAT` with a `compat node-id <release>` flag (the policy: a new setting line always comes with a flag), made by `seed`. A copied store directory keeps it. | Yes (before release) |
| 3 | Registry checkpoint inside `RootUpdate` | Yes (D1). The alternative (several records) is torn-unsafe. | One-way once released |
| 4 | Temp branch after a crash | Ephemeral flag plus a default TTL; sweep at mount start; replay its log first. | Yes |
| 5 | Pin targets | Commit, root record, file value. Directory subtrees are not addressable in the current metadata; say so. | Yes |
| 6 | CLI shape of `mount <hash> --temp` | `mount` already takes `<mountpoint>` as its positional argument. Use `mount <mountpoint> --store S --temp <commit>` (or `--commit <hash> --temp`). Needs the owner's choice. | Yes |
| 7 | `snapshot` command group | Remove it (no backward compatibility): `root commit --snapshot`, `root list --kind tag`, `root delete`, `root clone` replace create, list, delete, switch. | Yes |
| 8 | Per-root lock | A thin flock per root now, so #92 changes only the store-lock part. If the owner prefers "no work before needed", drop it and use the store lock; the mounted flag then comes from `store_lock_held` and the last `RootUpdate.owner`. | Yes |
| 9 | Format number | 9, incompat. `SegmentReader` skips unknown record types, so an older build would read a v2.4 store as if the registry and the new `RootUpdate` payload were absent. The header refusal is the protection. | One-way once released |
| 10 | Registry scale | Segment checkpoint now; prolly map later if pins from policies appear. | Yes |

## Integration points (internal boundaries)

| Boundary | Communication | Notes |
|----------|---------------|-------|
| `store.rs` <-> `registry.rs` | direct calls; registry has a leaf lock, no I/O under it | `commit_lock` (rank `Rename`, 2) is the outer lock for changes |
| `store.rs` <-> `wal` | `WalEntry` (new variants) through `log_mutation`, `install_root`, `rotate` | registry changes need the error and a sync |
| `segment` <-> everything that reads the store | `StoreState` (one type, one replay function) | replaces the `(root, snapshots)` and `(root, snapshots, log)` tuples in 10+ call sites |
| `gc/mod.rs` <-> `registry.rs` | `GcRoots {meta_roots, file_roots}` | the only coupling; the mark stays unchanged |
| `mount.rs` <-> `ctl.rs` | thread spawned in `start`, stopped in `Started::stop` | not in a read-only mount |
| `filesystem.rs` <-> `ctl.rs` | `timed_commit`, the commit gate | the ctl thread takes the gate like the timer does; it never holds `commit_lock` while it asks for the gate |
| CLI offline <-> daemon | the `ctl` spool; `gc.request` unchanged | #87 replaces the transport only |
| `rehash` <-> `registry` | target list, one atomic switch record | a commit is translated, not copied |

## Sources

All read directly in this repository (HIGH confidence for the facts about today's code):

- `crates/metadata/src/segment/mod.rs` (record types, `scan_store_with_log`, `load_store_from_segments`, `WriteLogRecords`, `last_per_version`), `segment/reader.rs` (unknown types skipped, CRC and sequence stop), `segment/switch.rs`, `segment/compaction.rs`
- `crates/metadata/src/wal/mod.rs` (`WalStrategy`, `cut`, `install_root`, `write_root_segment`, `remove_segments_before`, `rotate_segment`), `wal/per_op.rs` (`log_mutation`, `wal_entry_to_segment`)
- `crates/metadata/src/store.rs` (`begin_commit`, `finish_inner`, `rotate_wal`, `commit_root`, snapshot methods, `referenced_roots`, `for_each_referenced`, `load_from_root`, locking comment)
- `crates/metadata/src/gc/mod.rs`, `gc/background.rs`, `crates/metadata/src/rehash/mod.rs`, `crates/metadata/src/snapshot.rs`, `mount_lock.rs`
- `crates/slicefs-cli/src/mount.rs`, `snapshot.rs`, `gc.rs`, `online_gc.rs`, `commit_timer.rs`, `filesystem.rs` (`gc_start_with`, `commit_cut*`, `test_destroy`), `seed.rs`, `scrub.rs`, `stats.rs`, `oplog.rs`, `header.rs` (`lock_offline`, `store_lock_held`, `FORMAT_NUMBER`), `cli.rs`
- `docs/design/store-format.md`, `docs/design/write-log.md`
- GitHub issues #86, #88, #89, #90, #91 (the only comment with content is on #90: snapshot delete shipped in PR #222, root delete waits for #86)
- `.planning/PROJECT.md`

Not verified: the exact sync behaviour of `buffered.rs` strategies for non-`Op` records; that `uuid` with `v7` builds in this workspace; the size of a registry checkpoint at 10k refs (an estimate).

---
*Architecture research for: SliceFS v2.4 commits and refs*
*Researched: 2026-11-29*
