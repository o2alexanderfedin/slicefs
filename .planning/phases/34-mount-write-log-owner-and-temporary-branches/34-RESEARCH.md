# Phase 34: Mount, write-log owner and temporary branches - Research

**Researched:** 2026-11-30
**Domain:** SliceFS mount start, write-log ownership, the registry (refs), crash recovery, temporary branches (Rust workspace, no new packages)
**Confidence:** HIGH for the code facts (every claim below that names a file was read this session); MEDIUM for the three changes to CONTEXT wording (see Open Questions OQ1-OQ3)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

**Carried from Phases 31-33 (not reopened)**
- Each `RootUpdate` names the owner ref, the head commit, the tree root and the registry checkpoint. `check_head` checks that the owner's target is the head commit.
- A writable mount holds the store lock (exclusive) and the root lock `roots/<owner>.lock` for its whole life; a read-only mount takes the root lock shared only when the file exists (MNT-02).
- The expiry pass runs at mount start after replay, in offline `gc` and at the start of each changing command; it never removes the owner, the default or a held ref. Offline commands commit only when the write log is empty.
- Mount refuses a store that has refs and no default branch.
- No store backward compatibility; record layouts may change (format 9 stays unless a layout must change).
- Phase 33 review WR-02 (STATE.md): after `root delete --force` of the owner ref, the last `RootUpdate` has owner NIL and its head is named by no ref.

**Decided autonomously (reversible)**
- [Mount target] Q: "What does `mount` open?" -> Selected: "`--root <ref>` (selector rules of Phase 33) opens that ref's target commit and makes it the owner; without `--root`, the default branch; a branch or temp ref mounts writable, a tag or pin mounts read-only (writes give EROFS / the existing read-only error); `--read-only` on a branch still works" - MNT-01.
- [One mount per store] Q: "Can two refs of one store be mounted at once?" -> Selected: "no; the store lock stays exclusive for a writable mount, so a second writable mount of another ref is refused with the existing store-in-use message; #92 lifts this" - scope.
- [Log owner] Q: "Which ref owns a pending write log?" -> Selected: "the owner of the last `RootUpdate` before the log tail (the log after a root belongs to that root's owner); research must confirm that every write-log record follows a `RootUpdate` of the mounted owner and that nothing rotates the log before replay; add an owner field to the cut record only if research finds a gap" - MNT-03, P8.
- [Replay onto the owner first] Q: "Crash on B, then `mount --root A`?" -> Selected: "mount start replays B's tail onto B's tree and commits it (B's target moves), then expiry, then switches to A's tree before the first operation; A is unchanged; a read-only mount of A with a pending log of B refuses with a message to mount B (or A) writable once, because a read-only mount cannot commit" - MNT-03.
- [Detached head (WR-02)] Q: "Last `RootUpdate` has owner NIL?" -> Selected: "at mount start, if the head commit is the target of no ref, make a temp branch at it with the default TTL and print a note with its ID and the promote command, before the mount switches to the requested ref; so no state is freed silently" - closes WR-02; reversible.
- [Temp mount CLI] Q: "Shape?" -> Selected: "`slicefs mount <mountpoint> --store S --commit <hash> --temp` (D10); `<hash>` is a full commit hash only, checked by protocol C (closure verify; offline no GC runs); `--commit` without `--temp` is refused (no read-only commit mount in this phase); `--commit` and `--root` together are refused" - TMP-01.
- [Temp branch record] Q: "What is a temp branch?" -> Selected: "a ref of kind `temp` at the commit, `parent` = that commit, no `expires` while mounted (the root lock protects it); at clean unmount the mount commits, deletes the temp ref (`RefDel`) and prints its final commit hash on stdout" - TMP-01.
- [Temp TTL] Q: "TTL clock?" -> Selected: "default 24 h; a temp ref that a crashed mount left is replayed onto itself and committed at the next mount, then gets `expires = now + 24 h` (its head moved), with a note that names it and the promote command; the expiry pass reaps it when the TTL ends; nothing is reaped while its root lock is held" - TMP-02; replay-then-TTL keeps the crashed writes for 24 h instead of freeing them at once.
- [Promote] Q: "How is a temp branch promoted?" -> Selected: "`slicefs root set <store> <temp> kind branch`; `kind` becomes a reserved key of `root set`: only `temp` to `branch` is allowed, and it clears `expires`; other kind changes are refused" - TMP-03.
- [Unmount output] Q: "Where is the final hash printed?" -> Selected: "the `slicefs` mount process prints `temp branch <id> removed; final commit <hash>` on stdout at clean unmount; with `--json`, one JSON line" - TMP-01.
- [`--auto-snapshot`] Already removed (cli test refuses it, D15). Nothing to do.
- [Tests] Q: "How is MNT-03 proved?" -> Selected: "in-process crash tests that leave a write log through the request handlers (as in Phase 33 plan 02), then `mount --root A`; Docker `kill -9` crash rounds with refs come in Phase 36" - test-time budget.

### Claude's Discretion
- Exact messages, the JSON field names, where the temp logic lives (`mount.rs` vs a new module).

### Deferred Ideas (OUT OF SCOPE)
- Two mounts of one store at once (#92).
- A read-only mount of a raw commit without a temp branch.
- A `--ttl` flag on `mount --temp`.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| MNT-01 | `slicefs mount --root <ref>` mounts that branch writable (a tag mounts read-only); without `--root` the default branch is mounted | Q2 (mount start sequence), Pattern 1 (recover, then switch), Pattern 2 (read-only by kind), Pattern 8 (handler guard for EROFS) |
| MNT-03 | The write log records the ref that owns it: after a crash on ref B, `mount --root A` first replays B's log onto B and commits it, so no write is lost or applied to the wrong ref | Q1 (owner of every record: no cut-record field needed, one switch record is), Pattern 1, Pitfalls 1-3 |
| TMP-01 | `mount <mountpoint> --store S --commit <hash> --temp` mounts a commit through a new temporary branch, deleted at unmount (final hash printed) | Pattern 3 (create through `put_ref`), Pattern 4 (finish at `Started::stop`) |
| TMP-02 | A temporary branch has a default TTL of 24 h, counted from its last unmount or head move; one left by a crashed mount is reaped at the next mount after its write log is replayed | Pattern 5 (sweep after the replay), Q6 |
| TMP-03 | `slicefs root set <store> <temp> kind branch` turns a temporary branch into a persistent branch and clears its TTL | Pattern 7, Q8 |
</phase_requirements>

## Summary

The write-log owner needs **no owner field in the cut record**. The scan takes the owner only from the last `RootUpdate`, and every record after it is an operation of that owner, as long as one rule holds: the owner changes only through a `RootUpdate`, and it is written (synced) before the first operation of the new owner. Today that rule holds only because a mount always attaches to the owner of the last `RootUpdate`. `mount --root A` breaks it: if the mount loaded A's tree and logged A's requests without a `RootUpdate` for A, the scan would still name B as the owner of the log, and a crash would replay A's requests onto B's tree (Pitfall 8). So the phase needs one new step, "switch the head to the target", written before the write log of the mount is created. Nothing else in the code can rotate or commit the log before the mount replays it; the offline commands are already guarded (Q1).

`switch_base` does **not exist** in the code (only in the research documents). The primitive that does exist is `write_switch_segment` (used by rehash): one segment with one `RootUpdate`, written under a temp name, renamed, with every older segment removed. It must run while the log is empty and before `create_wal`, because it removes every older segment (including the segment a live WAL writes into). The recommended mount start is therefore "recover, then switch, then load as today": under the store lock, scan; replay and commit a pending log onto its own owner (`recover_pending_log`, reusable by Phase 35); resolve the target; for `--commit --temp` make the temp ref through `put_ref`; rescue a detached head (WR-02); switch the head to the target with `write_switch_segment`; then run today's loader at the new head. No change inside `DictMetadataStore` is needed.

A temp branch cannot be deleted with `del_ref` at unmount: `del_ref` refuses the owner ref (`store.rs:1646-1648`), and the WAL is shut down by then. Detaching the owner (owner NIL) would leave a head that no ref names, and the WR-02 rule would turn it into a new temp branch at the next mount. The recommended unmount is one atomic record: after the final commit, write a `RootUpdate` whose owner is the default branch and whose registry checkpoint no longer holds the temp ref. This changes the mechanism of the CONTEXT decision (`RefDel`), not its result (OQ3).

**Primary recommendation:** Build `mount::start` as `lock -> scan -> recover_pending_log -> resolve target (temp create, WR-02 rescue) -> write_switch_segment -> existing loader`, expose `recover_pending_log` for Phase 35, finish a temp mount in `Started::stop` with one switch-and-remove record, and add a handler-level EROFS guard so a tag mount refuses writes without relying on the kernel `RO` option.

## Findings by Question

Each fact has a file and line range. Where a discrete value is named, it is quoted verbatim.

### Q1. Write-log owner (MNT-03)

**Evidence that the owner of the log is the owner of the last `RootUpdate`:**
- The scan sets the head only at a `RootUpdate`, and clears the log there: `head = Some(Head { owner: state.owner, commit: state.commit, root: state.root });` and then `ops = 0;` [VERIFIED: crates/metadata/src/segment/mod.rs:166-181]. An operation record only adds to the count: `SegmentEntry::Op { .. } if !broken => ops += 1,` [VERIFIED: crates/metadata/src/segment/mod.rs:215]. `WriteLog::is_empty` is `self.ops == 0` [VERIFIED: crates/metadata/src/segment/mod.rs:259-261], so ref records never count as log.
- A `Cut` record carries no owner: `Cut payload: 16 bytes - prev_id(8) + records(8)` [VERIFIED: crates/metadata/src/segment/mod.rs:17-19]. A segment that a mount started (no `Cut`) only clears the "broken link" flag: `if first && !matches!(entry, SegmentEntry::Cut { .. }) { ... broken = false;` [VERIFIED: crates/metadata/src/segment/mod.rs:159-163]. So the requests of a mount "apply on top of what was replayed then", and the owner stays that of the last `RootUpdate`.
- `finish_inner` writes `owner` from the live `refs` state: `let (owner, commit_key, commit_time) = { let r = self.refs.lock(); match r.head {` [VERIFIED: crates/metadata/src/store.rs:1392-1394] and the record `RootState { owner, commit: commit_key, root: root_digest, registry: ... }` [VERIFIED: crates/metadata/src/store.rs:1477]. `r.owner` changes only in `attach_refs` [VERIFIED: crates/metadata/src/store.rs:1763-1770], which is called at load (`mount.rs`, `open_offline`) and in `detach_owner` (offline delete).

**Nothing rotates or commits the log before the mount replays it.** Every code path that deletes older segments:
- `write_root_segment` (the `install_root` of a commit) calls `remove_segments_before(dir, cut.root_id)`; `rotate_segment` calls `remove_segments_before(dir, new_id)`; `write_switch_segment` calls `crate::wal::remove_segments_before(dir, id)` [VERIFIED: crates/metadata/src/wal/mod.rs:390, 433; crates/metadata/src/segment/switch.rs:88].
- Callers of a commit in `slicefs-cli/src`: the commit timer thread (`commit_timer.rs:189`), the online GC (`gc_start` -> `commit_cut`, `filesystem.rs:2459`), `destroy` (`filesystem.rs:5803`), the replay commit in `start` (`mount.rs:627`), and the offline commit paths in `roots.rs:380, 745, 755` and `gc.rs`. The timer, the online GC and the flusher are started after the replay (`mount.rs:644-670`). [VERIFIED: grep of `MetadataStore::commit|.commit()|commit_head()|begin_commit|write_switch_segment|.rotate(` in crates/slicefs-cli/src]
- The offline paths commit only on an empty log: `Offline::finish` runs `MetadataStore::commit` only `if self.log_is_empty` (`roots.rs:379-382`); `run_delete` refuses `is_owner && !view.log_is_empty` and `gc && !view.log_is_empty` (`roots.rs:716-722`); `gc_report` runs its pass only `if state.log.is_empty()` (`gc.rs:218`); `rehash` refuses with `msg_log_pending` (`rehash.rs:171-172`). The offline write log drops request records and keeps ref records: `if self.drop_ops && matches!(entry, WalEntry::Op { .. }) { return Ok(Lsn(0)); }` and `without_ops` "still reach the segment (`--wal no-wal`)" [VERIFIED: crates/metadata/src/wal/per_op.rs:190-194, 73-77]. `create_wal` itself deletes nothing (`wal/mod.rs:442-466`).
- `put_ref` and `del_ref` append a synced `RefPut` / `RefDel` and never commit (`store.rs:1558-1660`).

**Gaps found (none is a missing owner field):**
1. **The switch itself (the real gap).** After `mount --root A` loads A's tree and starts a log, the last `RootUpdate` still names B unless a new `RootUpdate{owner=A}` is durable first. This is the only place where an operation could be attributed to the wrong ref. It is closed by the switch step (Pattern 1), not by a field.
2. **Crash between the recovery commit and the switch:** head = (B, B's replayed commit), log empty. The next start finds no log and only needs the switch. Safe.
3. **Crash during the switch:** `write_switch_segment` writes `segment-<n>.seg.tmp`, syncs, renames, syncs the directory, then removes older segments [VERIFIED: crates/metadata/src/segment/switch.rs:59-92]. Before the rename the old state stays; after it the new segment has the highest id and wins the scan. Safe. Precondition quoted from the code: "the caller holds the store lock (nothing else writes the segments), and every object that `state` ... reaches is durable (synced) before this call." (`switch.rs:62-65`). The log must be empty at the call: re-scan and assert immediately before.
4. **Offline `RefPut`/`RefDel` beside a pending log:** they land in a new segment with no operation records, after the last `RootUpdate`. They do not change the owner or the log, and the next commit (the recovery commit) folds them into the checkpoint, because `attach_refs` takes the scanned registry (`scan_store` applies `RefPut`/`RefDel` to it: `segment/mod.rs:201-209`). An offline `put_ref` of the owner is refused unless its target is the head commit (`store.rs:1588-1590`), so an offline command cannot move the owner's target away from the head.
5. **Crash between `RefPut(temp)` and the switch:** a temp ref that no one owns and that has no `expires`. Neither the replay rule nor `run_pass` removes it (`run_pass` looks only at refs with an end time: `expiry.rs:90-94`). Closed by the sweep (Pattern 5).
6. **`--wal no-wal`:** no operation records, so there is no tail to attribute. The switch is still done (one code path).

**Decision: no owner field in the `Cut` record.** Add instead (a) the switch record before the first operation, (b) an assertion `log.is_empty()` immediately before `write_switch_segment`, and (c) a test that scans after `start(--root A)` and a write and checks `head.owner == A` with a non-empty log (the proof that the tail is A's).

### Q2. Mount start sequence today, step by step

`run_mount` -> pre-flight (`dirty.check`, workers, mountpoint, `check_mountpoint_not_in_use`, `header::check`, macOS backend) -> `start` -> `fuser::mount` (blocks) -> `started.stop()` [VERIFIED: crates/slicefs-cli/src/mount.rs, `run_mount`].

`start` (`mount.rs:519-690`), in order:
1. `header::check(Want::Mount)`, `check_profile`, `access` (`ReadWrite` or `ReadOnly(flag)`), refuse `--hash` on a read-only store.
2. `ReadWrite`: `load_store_with` (`mount.rs:~85-170`): legacy-format refusal; `header::check`; **`header::lock_write_mount`** (exclusive store lock, line 113); `acquire_mount_lock` (a stale `mount.lock` is removed and made again, lines 119-130); **`scan_store`** (line 134) -> `head`, `registry`, `log`; `select_hash`; `store_io`; **`load_from_root(head.root)`** (line 149); `check_head` (151); `check_default` (152); **`attach_refs(RefsInit { owner: head.owner, node_id, head: Some((head.commit, head.root)), registry: state.registry })`** (157); `next_segment_id`; **`create_wal`** (163); sync `segments/`; `set_wal`.
3. `ReadOnly(flag)`: `lock_read_mount` (shared), `load_store_read_only_with` (`mount.rs:191-229`): refuses `mount.lock` present and `!state.log.is_empty()`; same `check_head`, `check_default`, `attach_refs`.
4. Root lock (`mount.rs:573-586`): `owner = meta.owner()`; NIL -> none; writable -> `RootLock::try_acquire(store, &owner, false)`; read-only -> `try_acquire_existing(.., true)`; `None` -> "ref {owner} is mounted by another process; unmount it first".
5. `SliceFsFilesystem::new`, `set_read_only(!access.is_read_write())`, `MountOption::RO` pushed into the config when read-only (`mount.rs:594, 602`), zstd level, dirty config.
6. Writable only (`mount.rs:623-639`): **`oplog::replay_log(&fs, segments)`**; when `applied + skipped > 0`: `commit`, `flush_wal`, print `Replayed {} request(s) from the write log ({} skipped).`; then **`expiry::run_pass(fs.meta(), store, Now::read().secs)`**.
7. `Arc::new(fs)`; `start_flusher`, `spawn_online_gc`, `spawn_commit_timer` (only if `commit_interval_secs > 0`).

**Where the change goes.** There is no function that changes the base tree of a live `DictMetadataStore`. `load_from_root(root)` builds a new store. The ARCHITECTURE document called the missing function `switch_base` ("`commit_root` becomes `switch_base`", ARCHITECTURE.md:64) but it was never written. Do **not** add an in-place switch: reload instead.

Recommended order, all inside `start` so a test can run it with no FUSE (as `start` does today; see `mount.rs` doc comment "Nothing here is process-wide"):

```
1  header::check, check_profile, access                           (as today)
2  lock_write_mount; acquire_mount_lock                            (as today; split out of load_store_with)
3  state = scan_store;  check_default(&state.registry)             (refusals before any write)
4  if !state.log.is_empty() { recover_pending_log(...)?; state = scan_store }   // replay onto head.owner, commit
5  target = resolve(args, &state.registry)       // --root | default | --commit --temp
6  --commit --temp: put_ref(temp) through open_offline            // protocol C inside put_ref
7  detached head (head.owner == NIL, no ref names head.commit, registry not empty): put_ref(temp, expires = now + 24h)
8  if target.id != state.head.owner { assert log empty; write_switch_segment(owner = target) }
9  load at the new head (today's load_store_with steps 4-6)       // owner = target, WAL created after the switch
10 root lock of the target; fs; (no replay: the log is empty)
11 expiry pass, then the sweep of orphan temp refs (Pattern 5)
12 flusher, online GC, commit timer                               (as today)
```

The online GC thread starts at step 12, after the temp ref of step 6 exists, so "no GC runs" holds for protocol C at step 6. The exclusive store lock also keeps every other process out.

### Q3. Read-only mount with a pending log

- Today a read-only mount (only a store with an unknown `ro_compat` flag) refuses two things: `mount.lock` present and a non-empty log: `if store_path.join("mount.lock").exists() { return Err(header::msg_lock_present(store_path, flag).into()); }` and `if !state.log.is_empty() { return Err(header::msg_log_pending(store_path, state.log.len(), flag).into()); }` [VERIFIED: crates/slicefs-cli/src/mount.rs:191-216]. Both messages talk about a feature flag (`header.rs:403-413`), so they are wrong for a tag mount on a store that this binary can write.
- `mount.lock` is left by every crash, so the first rule already refuses the mount after any crash, with or without a pending log [VERIFIED: mount.rs:119-130 shows a stale `mount.lock` is expected after a crash and is replaced by the next writable mount].
- **CONTEXT rule (refuse) is safe and is what the code does.** I could not prove a looser rule safe: a read-only open of a chunk store after a crash may find no usable index (`Index::rebuild` with `read_only` returns `Index::empty()` and "this read-only open reads every pack", `chunk-store/src/index.rs:497-501`), and I did not verify that every object of a crashed mount is then visible. [ASSUMED]
- **Better rule (OQ1, recommended): do not refuse a tag or pin mount on a store this binary can write.** Such a mount takes the same exclusive store lock and the same `mount.lock` as a writable mount, runs `recover_pending_log` (so the log is replayed and committed on its own owner), does **not** switch, then loads the tag's tree and mounts read-only. It never refuses for a log, and it needs no lock-kind decision before the lock (no race between a lock-free scan and the lock). One mount per store is already the rule, so holding the lock exclusive costs nothing. The refusal stays only for a `ro_compat` store, which cannot write: reword both messages to name the ref and the command ("mount branch `<name>` once with SliceFS `<release>` or later").
- A read-only mount must **not** run the expiry pass, the sweep, the WR-02 rescue, or create the root lock file (`try_acquire_existing(.., shared)` as today).

### Q4. Tag or pin mount read-only

**What makes a mount read-only today** [VERIFIED by reading `mount.rs:594-602` and `filesystem.rs:1663-1673`]:
1. `if !access.is_read_write() { config.mount_options.push(MountOption::RO); }`
2. `fs.set_read_only(!access.is_read_write());` (only effect: `test_destroy` returns early and commits nothing, `filesystem.rs:5785-5787`).
3. A read-only chunk store (`content::store_io_read_only`, `open_read_only_with_salt` with `read_only: true`, `content.rs:365-394`).
4. No WAL, no flusher, no GC, no commit timer, no `mount.lock`.

**There is no `EROFS` in the handlers.** A grep for `EROFS` in `handlers.rs`, `filesystem.rs`, `fuse_callbacks.rs` finds only a comment (`fuse_callbacks.rs:1102`), and `is_read_only()` has **no caller** in `crates/slicefs-cli/src` (only its definition, `filesystem.rs:1671-1673`). So read-only rests on the kernel honouring the `RO` option and on the chunk store refusing data writes. With no WAL, a metadata change such as `mkdir` would succeed in RAM and never persist. Whether FUSE-T / FSKit honour `ro` is not verified here. [ASSUMED] Tests cannot mount on the macOS host, and handler calls in a process bypass the kernel, so the in-process test of "a write gives a read-only error" needs a guard in the handlers.

**Recommendation (Pattern 8):** add `fs.is_read_only()` guards that return `libc::EROFS` to the mutating handlers: `handle_setxattr`, `handle_removexattr`, `handle_write*`, `handle_create*`, `handle_mkdir*`, `handle_mknod*`, `handle_symlink*`, `handle_link`, `handle_unlink`, `handle_rmdir`, `handle_rename`, `handle_setattr`, and `open` with a write flag (handler list: `handlers.rs`, `pub fn handle_*`). Replay calls the `*_at` handlers on a writable fs only, so the guard does not touch replay. Also set `fs.set_read_only(true)` for a tag/pin mount (the flag is per file system, not per store).

**Can a writable-capable store open one ref read-only under the exclusive lock?** Yes. Nothing ties `load_from_root` or `store_io_read_only` to a lock kind. The lock is chosen by `start` from `access` (`mount.rs:553-571`). A tag mount only has to skip `create_wal`, `mount.lock` (not needed: no write log), the root lock file creation (use `try_acquire_existing`), and the threads. Split the single `access.is_read_write()` of `start` into two values: `store_writable` (the header) and `mount_writable` (store writable and the target kind is branch or temp). The uses are `mount.rs:577, 590, 593, 602, 604, 662`.

### Q5. Temp branch: `--commit <hash> --temp`

**Creation (protocol C), reuse `put_ref`.** `pins.rs::run_add` makes a pin at a raw hash with `off.meta.put_ref(RefEntry { id, kind: RefKind::Pin, target: plan.target, created_at, parent: None, props })` [VERIFIED: crates/slicefs-cli/src/pins.rs:89]. `verify_closure` is `pub(crate)` in the `metadata` crate (`gc/mod.rs:367`), so the CLI cannot call it; `put_ref` is the only entry. `put_ref` checks `entry.validate()`, that the target is a commit (`RefChangeError::NotACommit`), `MAX_REFS`, the checkpoint size, then verifies the closure when no ref and not the head names the target, and refuses while a GC runs (`GcRunning`) [VERIFIED: crates/metadata/src/store.rs:1558-1640]. `with_offline_store` takes the store lock itself, so a mount cannot call it; but `open_offline(store, &StoreLock, &StoreState)` (`roots.rs:353`) takes the lock only as proof and works with the lock that the mount holds. Create the temp ref as: `let off = open_offline(store, &locks.store, &state)?; off.meta.put_ref(entry)?; off.abort()?` then re-scan. The entry: `kind: RefKind::Temp`, `target: <commit>`, `parent: Some(<commit>)`, `created_at: now.secs`, no `expires`, id `RefId::new_v7(now.ms, content::random_bytes::<10>()?)` as `pins.rs` does. The hash must be a full 66-hex key: `ObjectKey::from_hex(h)` (`pins.rs:59-65`). A hash that is not a commit gives `NotACommit` before any record is written; a damaged state gives `TargetUnresolved`.

**Unmount path.** All clean-unmount routes return from `fuser::mount` and then reach `started.stop()`:
- SIGTERM, SIGINT, SIGHUP: the handler writes a pipe, a thread calls `try_soft_unmount`, "the FUSE session then ends normally, so `destroy()` does the final commit" [VERIFIED: crates/slicefs-cli/src/signals.rs:1-9]. A second signal ends the process at once (same file): crash rule.
- `slicefs unmount <mp> [--store S]`: soft unmount, then process kill, then force unmount; then waits for the daemon to exit ("until the store lock is free" with `--store") [VERIFIED: crates/slicefs-cli/src/unmount.rs:1-14]. The temp cleanup runs in `stop()` before the store lock drops, so `unmount --store` returns after the cleanup.
- macOS FSKit / FUSE-T: `fuset_watch` ends the session when the mount is gone, so `destroy` runs [VERIFIED: crates/slicefs-cli/src/fuset_watch.rs:1-12].
- Not clean (the crash rule applies, TTL via the sweep): `kill -9`, power loss, `std::process::abort()` when workers stay busy after `DRAIN_WAIT` (`fuse_callbacks.rs:204-210`), the abort hook of POOL-03, a second signal.

**Where to commit and delete.** `destroy` runs `shutdown()` -> `test_destroy`: finalizes open cells, `meta.commit()`, `meta.shutdown_wal()`, `content.close()` (`filesystem.rs:5780-5813`). After that the WAL is shut down and the chunk store is closed. Do the temp cleanup in `Started::stop` **after `drop(fs)` and before `drop(root_lock)`** (stop order is flusher, online GC, commit timer, fs, root lock, `mount.lock`, store lock: `mount.rs:693-727`). Steps: (1) before `drop(fs)`, read `fs.meta().head_commit()` for the final hash; (2) after the drop, `scan_store`; (3) if `!log.is_empty()` or the final commit failed, keep the temp ref (the crash rule replays it) and print a warning; (4) else write the switch record to the default branch with the temp ref omitted (OQ3); (5) remove the lock file with `RootLock::remove(self)` (`roots.rs:122-124`); (6) print `temp branch <id> removed; final commit <hash>` (or one JSON line). `stop` today returns `()`; return a small report so `run_mount` can print (it does not receive `--json` today: `main.rs:25-44`, pass it in or print from `main`).

`del_ref` cannot be the removal. It refuses the owner: `if r.owner != RefId::NIL && *id == r.owner { return Err(RefChangeError::OwnerRef(*id)); }` [VERIFIED: crates/metadata/src/store.rs:1644-1648]. The precedent for deleting an owner is the offline `run_delete`: `off.detach_owner(); MetadataStore::commit(&off.meta)` then `del_ref` (`roots.rs:743-750`), which leaves owner NIL. Using it here would leave the head `C_final` named by no ref, and the WR-02 rule would resurrect it as a temp ref at the next mount. A switch to the default branch avoids both.

**How `stop` orders the drops.** `Started` fields drop in declaration order too (`root_lock`, `lock`, `store_lock` are last on purpose, `mount.rs:480-510`); `stop()` destructures and drops explicitly. The temp cleanup sits between `drop(fs)` and `drop(root_lock)`.

### Q6. Crashed temp ref

- **Replay onto itself is the generic recovery.** After a crash with the temp ref T mounted, the last `RootUpdate` names T as owner and the tail is T's. Step 4 of Q2 loads T's tree (`head.root`), replays, commits: `finish_inner` moves the owner entry to the new commit and keeps its other fields: `Some(e) => RefEntry { target: commit_key, ..e.clone() }` (`store.rs:1420-1424`, inside the block that starts `if let Some(time) = commit_time && owner != RefId::NIL`) [VERIFIED: crates/metadata/src/store.rs:1420-1424]. No special case is needed.
- **Set `expires` = now + 24 h after the replay, in the sweep (Pattern 5).** Do not set `expires` at creation: a mount longer than 24 h that later crashes would find the TTL already over and the next pass would reap committed work. Do not refresh it on each commit: no registry change is made by a commit timer today. So: no `expires` while mounted, and the sweep sets it at the next mount start for every temp ref that is not the owner, has no `expires`, and whose lock is not held.
- Site: the sweep runs in `start` right after the existing `expiry::run_pass` (`mount.rs:638`), on `fs.meta()` (WAL attached, so `put_ref` works). A temp ref that is not the owner has a target that the registry names, so `put_ref` is "named" and does no verify (`store.rs:1586-1587`). Test "held" with `RootLock::is_held(store, &id)` (opens an existing file, creates none: `roots.rs:113-118`).
- One TTL constant: `const TEMP_TTL_SECS: u64 = 86_400;` (the registry has `parse_ttl("24h")` but no named default; `grep` finds no `DEFAULT_TTL`). [VERIFIED: grep of crates/*/src]
- Note text on stderr: `note: temporary branch <id> was left by a mount that did not end; it ends <UTC>; keep it with: slicefs root set <store> <id> kind branch`.

### Q7. Detached head (WR-02)

- **When it exists:** `head.owner == RefId::NIL` and the registry is non-empty and no ref targets `head.commit`. `check_head` guarantees that a non-NIL owner names the head commit (`mount.rs:236-276`), so a non-NIL owner is never detached. Owner NIL arises from `Offline::detach_owner` (`roots.rs:396-399`, used by `run_delete` of the owner) and from a store made without refs.
- **A store with an empty registry must not trigger the rescue.** Tests mount such stores (`DictMetadataStore::new` without a seed). A new temp ref there would also make `check_default` refuse the next mount. Rule: `!registry.is_empty() && head.owner == NIL && !registry.iter().any(|e| e.target == head.commit)`.
- **Make the rescue ref before the switch, only on a writable path** (a read-only mount does not switch away from the head, and the head is a GC root as long as it stays). Use `open_offline` + `put_ref(RefEntry { kind: RefKind::Temp, target: head.commit, parent: Some(head.commit), props: { expires: now + 24 h } })`. The target is the head commit, so `named` is true and nothing is verified. Order after the recovery commit (the replay on a detached head moves the head to a new commit, which is then what the rescue names).
- A temp ref with a TTL is what CONTEXT decided. State the consequence in the note: the user has 24 h to promote it.
- The temp unmount switch (Q5) never leaves owner NIL, so it never triggers the rescue.

### Q8. Promote: `root set <store> <temp> kind branch`

- Today `run_set` matches the key: `"name"`, `PROP_DEFAULT`, `PROP_EXPIRES` (refused), and `_ =>` free text [VERIFIED: crates/slicefs-cli/src/roots.rs:548-580]. So `root set <ref> kind branch` today **stores a property named `kind`** and changes nothing. That is a trap; add an explicit arm before `_`.
- `kind` is the `RefEntry.kind` field, not a property: `pub enum RefKind { Branch = 0, Tag = 1, Pin = 2, Temp = 3, }` and `pub kind: RefKind,` [VERIFIED: crates/metadata/src/registry.rs:241-246, 270-281]. `apply_put` replaces the whole entry by id (`registry.rs:~611-615`), and `RefEntry::encode` writes `self.kind as u8`, so a `RefPut` with a new kind works through `put_ref` with no format change.
- The arm: require `value == Some("branch")` and `entry.kind == RefKind::Temp`, set `entry.kind = RefKind::Branch`, `entry.props.remove(PROP_EXPIRES)`; every other `kind` value or source kind is refused with a message that names the allowed change. One `RefPut`, so the kind and the TTL change atomically. Also give `root unset <ref> kind` a clear refusal (today it says "has no property kind").
- A temp ref that is the owner of a crashed log can be promoted offline: `put_ref` of the owner entry is accepted when its target equals the head commit (`store.rs:1588-1590`), and the crashed temp's registry target is its last commit, which is the head.
- Reachable states in this phase: only a temp ref that a crash left, and the WR-02 rescue ref. A temp ref of a live mount cannot be promoted yet (every offline command refuses a held store; the live `ctl/` spool is Phase 35). Say so in `docs/user/roots.md`.

### Q9. Tests (summary; the full map is in Validation Architecture)

- **How Phase 33 left a log:** `leave_a_crash_log(store)` in `root_commands_tests.rs:1031-1046`: `common::load_attached`, `meta.set_wal(create_wal(WalConfig::PerOp, ..., next_segment(store)))`, `SliceFsFilesystem::new`, `handlers::handle_create` + `handle_write` + `handle_release`, `fs.meta().flush_wal()`, `std::mem::forget(fs)`. `load_attached` attaches to the owner of the last `RootUpdate` (`tests/common/mod.rs:48-59`).
- **In-process crash with no leaked lock (better for Phase 34):** `Started::stop()` without `fs.shutdown()` performs no commit (there is no `Drop for SliceFsFilesystem`; `impl Drop` exists only for `StepEnd`, `CellGuard`, `ExclusiveWait`, `ThrottledNow`, `ReplayGuard`, `filesystem.rs:618, 782, 1113, 1129, 2136`), so it leaves exactly the log of a `kill -9` and releases the flocks. Do not `mem::forget` a `Started`: the leaked store flock would block the next `start` in the same test process. For a crash on B: `start(root = B)`, write through the handlers on `started.fs`, `started.fs.meta().flush_wal()`, `started.stop()`. A clean unmount in a test is `started.fs.shutdown()` then `started.stop()`.
- **Start/stop with no host mount:** `slicefs_cli::mount::start(&store, &StartArgs {..}, None)` and `started.stop()` are used in `root_commands_tests.rs:454, 982, 1002` and `pin_expiry_tests.rs:995`. Add `root: Option<String>`, `commit: Option<String>`, `temp: bool` to `StartArgs` (it derives `Default`). A test for "tag mount is read-only" can check `started.config.mount_options.contains(&MountOption::RO)`, `started.fs.is_read_only()` and the handler `EROFS` results (as `ro_compat_mount_writes_nothing` does for the flag store, `mount.rs:1489-1510`).
- **No `now` hook is needed.** Plant a past `expires` with the library (`plant()` in `pin_expiry_tests.rs`) and start again.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Owner of a write-log tail | Database / Storage (segment `RootUpdate`) | API / Backend (`mount::start` writes the switch) | The owner is stored in the segment record; the mount must write a new one before the first request |
| Recover a pending log onto its owner | API / Backend (`mount.rs`, `oplog::replay_log`) | Database / Storage (commit, `RootUpdate`) | Replay needs the file system handlers; the commit is the metadata store |
| Switch the head to the target | Database / Storage (`write_switch_segment`) | API / Backend (caller, store lock held) | One atomic record; needs the store lock and an empty log |
| Choose the target and kind (writable or read-only) | API / Backend (`mount.rs`) | Browser / Client: none | Command-line decision |
| Read-only enforcement | Frontend Server (FUSE `RO` option) | API / Backend (handler `EROFS` guard) | The kernel option is not proven on every backend; the guard is the testable layer |
| Temp ref create, finish, sweep | API / Backend (`mount.rs` or a new module) | Database / Storage (`put_ref`, switch record) | Lifecycle of the mount process |
| Promote (`root set kind`) | API / Backend (`roots.rs`) | Database / Storage (`RefPut`) | Offline command through the offline driver |
| TTL expiry | API / Backend (`expiry::run_pass`) | Database / Storage (`RefDel`) | Existing pass; unchanged |

## Standard Stack

This phase adds **no new package**. All work is in the existing workspace crates.

### Core
| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `metadata` (workspace) | path | `put_ref`, `del_ref`, `write_switch_segment`, `scan_store`, `RefEntry`, `RefKind` | The registry and the segments live here; do not add parallel code |
| `slicefs-cli` (workspace) | path | `mount::start`, `roots::open_offline`, `expiry::run_pass`, `oplog::replay_log` | Existing mount and offline machinery |
| `clap` (workspace, already used) | per `Cargo.lock` | `--root`, `--commit`, `--temp` flags with `requires` / `conflicts_with` | Already the CLI parser (`cli.rs`) |
| `serde_json` (already used) | per `Cargo.lock` | the `--json` line of the unmount message | Already used by `roots.rs` |

### Supporting
| Library | Version | Purpose | When to Use |
|---------|---------|---------|-------------|
| `tempfile` (dev) | per `Cargo.lock` | store fixtures | All new tests |
| `libc` (already used) | per `Cargo.lock` | `EROFS` in the handler guard | Pattern 8 |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| Reload after `write_switch_segment` | In-place `switch_base` on `DictMetadataStore` | In-place needs the roots, inode counters and caches of five trees swapped under a live store: high risk, no benefit |
| Switch segment before `create_wal` | `attach_refs(owner=A)` + unchanged-tree `commit()` on the loaded store (like `detach_owner`) | Works through the normal WAL (`cut`, `install_root`), but depends on the commit seeing the root digest equal to the head tree; if the digests differ it writes a new commit and moves A's target by accident. The switch segment writes the exact state |
| Clean unmount: switch to default with the temp omitted | `detach_owner` + commit + `del_ref` (`run_delete` path) | Leaves a head that no ref names; the WR-02 rule would then make a new temp ref |

**Installation:** none.

**Version verification:** `cargo --version` gives `cargo 1.95.0-nightly (fe2f314ae 2026-01-30)`; `rustc 1.95.0-nightly (9e79395f9 2026-02-10)` [VERIFIED: shell this session].

## Package Legitimacy Audit

No external package is installed or added by this phase, so no legitimacy check is needed. (`gsd-tools query package-legitimacy check` was not run: there is nothing to check.)

## Architecture Patterns

### System Architecture Diagram

```
 slicefs mount <mp> --store S [--root REF | --commit H --temp]
        |
        v
 run_mount: pre-flight (dirty, workers, mountpoint, header) --> start(args)
        |
        v
 header::check --> access
        |
        +-- ReadOnly(flag) (unknown ro_compat) --> shared lock --> r/o loader (target's tree)
        |                                          refuse if mount.lock / log pending
        v
 ReadWrite: lock_write_mount (exclusive) --> acquire_mount_lock
        |
        v
 scan_store --> StoreState{head(owner,commit,root), registry, log}
        |   check_default (refuse before any write)
        |
        +-- log not empty --> recover_pending_log: load at head, replay_log, commit, close
        |                       (owner = head.owner; the tail is replayed onto its own ref)
        |                       --> scan_store again (log must be empty)
        v
 resolve target:  --root REF (branch/tag/pin; temp refused with hint)
                  default branch (no flags)
                  --commit H --temp: open_offline + put_ref(Temp @ H)   [protocol C]
        |
        |  writable path only:
        |   detached head? (owner NIL, registry non-empty, no ref at head.commit)
        |     --> put_ref(Temp @ head.commit, expires = now + 24h) + note
        v
 tag / pin ----> NO switch; load tag's tree; r/o mode; no WAL; MountOption::RO
 branch / temp -> assert log empty; write_switch_segment(RootUpdate{owner=target, commit, tree, registry})
        |
        v
 load at the new head (today's loader) --> create_wal --> root lock of target
        |
        v
 SliceFsFilesystem --> expiry::run_pass --> sweep orphan temp refs (set expires = now+24h)
        |
        v
 flusher, online GC, commit timer --> fuser::mount (blocks)
        |
        v   (SIGTERM / slicefs unmount / FUSE-T watcher --> destroy: final commit, WAL shutdown)
 started.stop(): flusher, GC, timer joined --> final hash read --> drop(fs)
        |
        +-- temp mount, log empty --> write_switch_segment(owner = default, temp omitted)
        |                              --> remove roots/<T>.lock --> print "temp branch <id> removed; final commit <hash>"
        +-- log not empty / commit failed --> keep temp ref (crash rule), warn
        v
 drop root lock, mount.lock, store lock
```

### Recommended Project Structure

```
crates/slicefs-cli/src/
├── mount.rs            # start(): split load_store_with into lock + scan + open_head; call the steps below
├── mount_target.rs     # NEW (discretion): resolve target, recover_pending_log, switch, temp create/finish, sweep, rescue
├── roots.rs            # run_set: new `kind` arm
├── cli.rs              # Mount: --root, --commit, --temp (clap requires/conflicts_with)
├── handlers.rs         # EROFS guard in the mutating handlers
└── expiry.rs           # unchanged (the sweep lives next to it or in mount_target.rs)
crates/slicefs-cli/tests/
├── mount_roots_tests.rs    # NEW: MNT-01, MNT-03 (in-process, no FUSE)
└── temp_branch_tests.rs    # NEW: TMP-01..03, WR-02
docs/user/roots.md, docs/design/write-log.md   # updated in the same plans
```

### Pattern 1: recover, then switch (MNT-03)

**What:** Under the exclusive store lock, replay a pending log onto its own owner and commit; then write one `RootUpdate` for the target; then load as today.
**When to use:** every writable mount start.
**Example (skeleton; names of existing items are verified, new names are proposals):**
```rust
// Source: crates/metadata/src/segment/switch.rs:59-92 (write_switch_segment), mount.rs:623-639 (replay)
let state = scan_store(&segs)?;
let state = if !state.log.is_empty() {
    recover_pending_log(store, &locks, args)?;      // load at head, replay_log, MetadataStore::commit, close
    scan_store(&segs)?
} else { state };
assert!(state.log.is_empty(), "the log must be empty before the switch removes older segments");
let head = state.head.expect("a committed head");
if target.id != head.owner {
    let commit = read_commit(&mut NodeReader(cs), &target.target)?;      // the tree of the target
    write_switch_segment(&segs, &RootState {
        owner: target.id,
        commit: target.target,
        root: commit.tree,
        registry: state.registry.encode_checkpoint(),
    })?;
}
// then load_from_root(commit.tree), attach_refs(owner = target.id), create_wal(..) as today
```
Always commit in `recover_pending_log` when the scan said the log is non-empty (not only when `applied + skipped > 0`): a commit with an unchanged tree still installs a root and closes the log generation (`store.rs:1386-1394`, the `Some((c, t)) if t == root_digest` branch). Keep the `Replayed N request(s)` message and add the ref (name or ID).

### Pattern 2: read-only by kind (MNT-01)

Branch and temp: writable. Tag and pin: read-only (no switch, no WAL, no threads, `MountOption::RO`, `fs.set_read_only(true)`, handler guard). A tag or pin target loads `read_commit(target).tree` as the base, not `head.root`. Under OQ1's recommendation the lock is still the exclusive store lock of a writable store.

### Pattern 3: temp creation (TMP-01)

`open_offline` + `put_ref(Temp)` + `abort()`, then re-scan and switch (Pattern 1 makes the new temp ref the owner). A crash between the two leaves a temp ref with no owner: the sweep (Pattern 5).

### Pattern 4: temp finish in `Started::stop` (TMP-01)

Described in Q5. `Started` gets a `temp: Option<RefId>` field and `stop` returns a report. The switch record's registry is `registry.clone()` with `apply_del(&temp_id)`, then `encode_checkpoint()`; the target is `registry.default_ref()` (exists by `check_default`). Read the default's tree with a fresh `content::store_io_read_only(store)` (the writable chunk store was closed by `destroy`).

### Pattern 5: sweep of orphan temp refs (TMP-02)

After `expiry::run_pass` in `start`: for each `RefEntry` with `kind == Temp`, `id != owner`, `expires_at().is_none()` and not `has_bad_expires()`, and `!RootLock::is_held`, `put_ref(entry with expires = now + 86_400)` and print the note. Covers: a `kill -9` of a temp mount (after its tail was replayed), a crash between `RefPut` and the switch, a crash between the final commit and the cleanup, and the WR-02 case (that ref already has `expires`).

### Pattern 6: WR-02 rescue

Q7. Runs only on the writable path, before the switch.

### Pattern 7: promote

Q8. One arm in `run_set`.

### Pattern 8: handler guard

```rust
// Source: filesystem.rs:1663-1673 (is_read_only), handlers.rs (pub fn handle_*)
if fs.is_read_only() { return EmptyResult::Error(libc::EROFS); }   // per result type: AttrResult/EntryResult/CreateResult/WriteResult/EmptyResult
```
Check the exact error variant of each result enum before writing (`handlers.rs` result types); the planner must read them, they are not quoted here.

### Anti-Patterns to Avoid
- **Writing the switch segment with a live WAL:** `write_switch_segment` removes every older segment, including the one the WAL appends to (`switch.rs:88`). Switch before `create_wal`.
- **`mem::forget(Started)` in tests:** the store flock stays held in the test process.
- **Deleting a temp ref with `del_ref` while it is the owner:** refused (`OwnerRef`).
- **Setting `expires` on a temp ref at creation:** reaps committed work of a long mount that crashes.
- **Running the expiry pass, the sweep, or the rescue on a read-only mount:** a read-only mount writes nothing.
- **Resolving `--root` before the lock:** resolve under the lock (Q3's recommendation avoids a second resolve).

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Atomic head change | a new record type or an in-place store swap | `write_switch_segment` | Already atomic (tmp, sync, rename, dir sync, remove older); used by rehash (`rehash.rs:321`) |
| Temp ref creation with a closure check | a copy of `verify_closure` | `DictMetadataStore::put_ref` | `verify_closure` is `pub(crate)`; `put_ref` also checks kind, size, `MAX_REFS` and a running GC |
| Ref selection | parsing IDs and names | `Registry::resolve(sel, accept)` | Name before prefix, ambiguity, `WrongKind`, at least 6 hex digits (`registry.rs:~835-900`) |
| Replay of the log | a second replay loop | `oplog::replay_log` | Streaming, bounded memory, handles open orphans and inode numbers |
| "Is it mounted" | reading `mount.lock` | `RootLock::is_held` | MNT-02: only the flock decides |
| Expiry of the temp ref | a new reaper | `expiry::run_pass` + the `expires` property | One pass, one `now`, high-water guard |
| Time to live text | new parsing | `registry::parse_ttl` (only for display) and a single `TEMP_TTL_SECS` | The stored value is absolute seconds |

**Key insight:** every durable step of this phase is one existing record type (`RootUpdate`, `RefPut`, `RefDel`). Do not add a record, a field, or a lock file kind.

## Runtime State Inventory

Not a rename or migration phase. The changes touch no stored name: omitted by rule. One related fact for the planner: `roots/<id>.lock` files for a removed temp ref are removed with `RootLock::remove` (best effort) at the cleanup; a crash can leave an unheld file, which is harmless (`root list` shows `mounted` only for a held lock, `roots.rs:113-118`).

## Common Pitfalls

### Pitfall 1: Operations of A attributed to B
**What goes wrong:** `mount --root A` loads A's tree but the last `RootUpdate` still names B; a crash replays A's writes onto B's tree.
**Why it happens:** the owner is stored only in `RootUpdate` (`segment/mod.rs:175`).
**How to avoid:** the switch record before `create_wal`; test with a crash after the first write on A.
**Warning signs:** a test that always unmounts cleanly; `head.owner` in the scan not equal to the mounted ref while a log exists.

### Pitfall 2: The switch deletes a pending log
**What goes wrong:** `write_switch_segment` removes all older segments; if the log is not empty, the writes are gone.
**How to avoid:** `recover_pending_log` always commits on a non-empty log; re-scan and assert `log.is_empty()` immediately before the switch; abort the mount otherwise.

### Pitfall 3: Recovery without the mount's settings
**What goes wrong:** replay of `Op::Write { data }` writes new content objects (`oplog.rs:326`); with another hash, zstd level or dirty config than the mount, the replayed data differs from a normal mount.
**How to avoid:** the recovery handle is built with the same `select_hash`, `set_zstd_level` and `set_dirty_config` as the mount (share one `open_head` helper). `--hash` on a read-only store stays refused.

### Pitfall 4: Temp ref with no owner and no TTL
**What goes wrong:** a crash after `RefPut(temp)` and before the switch leaves a GC root forever (PITFALLS P16).
**How to avoid:** the sweep covers every temp ref that is not the owner and not held. Test: crash between the two steps (stop the start after the put).

### Pitfall 5: WR-02 rescue on a store with no refs
**What goes wrong:** the head of a refless store is "named by no ref"; a rescue ref would then make `check_default` refuse the next mount.
**How to avoid:** the registry must be non-empty (Q7).

### Pitfall 6: The temp unmount recreates a detached head
**What goes wrong:** deleting the temp ref by detaching the owner leaves head `C_final` named by no ref; the next mount makes a temp ref for it.
**How to avoid:** switch to the default branch with the temp ref omitted (OQ3).

### Pitfall 7: `kind` as a free property
**What goes wrong:** `root set <ref> kind branch` works today as a property named `kind` (the `_` arm), so a missing arm looks like success.
**How to avoid:** add the arm and a test that a temp ref really becomes a branch and loses `expires`.

### Pitfall 8: Read-only is only a kernel option
**What goes wrong:** no handler checks `is_read_only()`; a backend that ignores `ro` accepts `mkdir` in RAM that never persists.
**How to avoid:** Pattern 8.

### Pitfall 9: A GC running when a raw-hash ref is made
**What goes wrong:** `put_ref` refuses with `GcRunning` while a GC runs (`store.rs:1578-1640`, the `gc_running` closure and the retry loop).
**How to avoid:** create the temp ref before `spawn_online_gc` and under the exclusive store lock (Q2 steps 6 and 12).

### Pitfall 10: The expiry pass removes the target
**What goes wrong:** an ended `--root <ref>` could be removed before it is mounted.
**How to avoid:** resolve first; the pass skips the owner, and the root lock of the target is taken before the pass (`mount.rs:577` comes before `mount.rs:638`). Refuse a temp target for `--root` (OQ2), so this only concerns a pin, which is read-only and skips the pass.

### Pitfall 11: Output lost for a background mount
**What goes wrong:** the final hash goes to stdout of the daemon; if the daemon is started in the background its stdout may be lost, and `slicefs unmount` does not print it.
**How to avoid:** document it in `docs/user/roots.md`; the hash is the head commit that the temp ref had, readable only by the daemon.

## Code Examples

### Existing: the offline open that a mount can reuse with its own lock
```rust
// Source: crates/slicefs-cli/src/roots.rs:353-368 (open_offline signature and body, read this session)
pub(crate) fn open_offline(store: &Path, _lock: &StoreLock, state: &StoreState) -> Result<Offline, Box<dyn Error>>
```

### Existing: the switch primitive
```rust
// Source: crates/metadata/src/segment/switch.rs:66
pub fn write_switch_segment(dir: &Path, state: &RootState) -> Result<u64, SegmentError>
// Source: crates/metadata/src/segment/mod.rs:514-519
pub struct RootState { pub owner: RefId, pub commit: ObjectKey, pub root: ObjectKey, pub registry: Vec<u8> }
```

### New: the promote arm
```rust
// Source: shape of run_set, crates/slicefs-cli/src/roots.rs:548-580
"kind" => {
    if value != Some("branch") || entry.kind != RefKind::Temp {
        return Err(format!("ref {}: only a temp branch can become a branch: root set <store> <ref> kind branch", entry.id).into());
    }
    entry.kind = RefKind::Branch;
    entry.props.remove(PROP_EXPIRES);
}
```

### New: clap shape (D10)
```rust
// Source: pattern of crates/slicefs-cli/src/cli.rs Mount (args use #[arg(long)])
#[arg(long, value_name = "REF", conflicts_with = "commit")] root: Option<String>,
#[arg(long, value_name = "HASH", requires = "temp")] commit: Option<String>,
#[arg(long, requires = "commit")] temp: bool,
```
`--commit` without `--temp` and `--commit` with `--root` are refused by clap; add the CLI parse tests next to `test_mount_basic` in `cli.rs`.

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| Mount always opens the head; owner never changes | Mount opens any ref; owner changes through one switch record | This phase | The head and the owner now move only through a `RootUpdate` |
| One `RootUpdate` per commit only | Switch record at mount start and at temp unmount | This phase | Same record type, written by `write_switch_segment` |

**Deprecated/outdated:** `switch_base` as an in-place store method (ARCHITECTURE.md:64) is not built; the reload approach replaces it.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | A read-only open of the chunk store after a crash may not see every object, so a tag mount should not run before recovery (the CONTEXT refusal is therefore safe) | Q3 | If wrong, OQ1's alternative is not needed, but nothing breaks: the exclusive-lock tag mount is still safe |
| A2 | FUSE-T / FSKit may not honour the `ro` mount option | Q4 | If they do honour it, the handler guard is only defense in depth |
| A3 | `fuser` calls `destroy` for every session end that the signals and the FUSE-T watcher cause | Q5 | If a path skips `destroy`, the log is non-empty at `stop`, the temp ref is kept, and the crash rule applies: safe, no loss |
| A4 | An unchanged-tree commit after `attach_refs` would produce the same root digest as the head tree | Alternatives Considered | Only relevant to the rejected alternative |
| A5 | `Started::stop` without `fs.shutdown()` leaves a log that equals a `kill -9` (no `Drop` commit) | Q9 | If a drop path commits, tests need another crash helper (`leave_a_crash_log`); verify in plan 1 with one test |
| A6 | A temp ref that the sweep keeps for 24 h is acceptable for tests that plant a past `expires` | Pattern 5 | Low |
| A7 | The handler result enums each have an error variant that carries an errno | Pattern 8 | The guard needs per-enum code; read `handlers.rs` before writing |

## Open Questions (RESOLVED)

1. **OQ1: tag or pin mount on a store this binary can write (CONTEXT: refuse when a log is pending).**
   - What we know: the CONTEXT rule is what `load_store_read_only_with` does (`mount.rs:191-216`), and `mount.lock` makes it refuse after any crash. A tag mount with the exclusive lock, the same recovery and no switch never needs to refuse, and it removes the lock-kind race.
   - What's unclear: the owner wrote "a read-only mount cannot commit"; the recommended rule lets the mount process commit once at start (the replay), then mount read-only.
   - **Recommendation:** use the exclusive-lock recovery for tag and pin mounts on a writable store (less code, no refusal trap). Keep the CONTEXT refusal for a `ro_compat` store and reword its messages to name the ref and the release. If the owner prefers the literal CONTEXT rule: take the shared lock, use the r/o loader for the target's tree, refuse on `mount.lock` or a non-empty log with new text. Plan 1 should state which one the owner picked.
   - RESOLVED: CONTEXT [Research OQ1]: on a store this release can write, a tag or pin mount takes the exclusive store lock, replays a pending log onto its owner and commits, does not switch, and mounts read-only; the refusal stays only for `ro_compat` stores. Built in 34-05.
2. **OQ2: `--root <temp ref>`.**
   - What we know: CONTEXT says "a branch or temp ref mounts writable". Mounting a crashed temp ref needs a TTL refresh at its clean unmount (the TTL counts from the last unmount), which means another registry write after the WAL is shut down.
   - **Recommendation:** refuse `--root` of a temp ref with the hint `promote it first: slicefs root set <store> <id> kind branch`. Promote already exists and is the intended rescue path; this saves the refresh code. Reversible.
   - RESOLVED: CONTEXT [Research OQ2]: `--root <temp ref>` is refused with the promote hint. Built in 34-02 Task 3.
3. **OQ3: temp removal mechanism (CONTEXT: `RefDel`).**
   - What we know: `del_ref` refuses the owner; the WAL is shut down by `destroy`; owner-NIL leaves a detached head that the WR-02 rule would turn into a new temp ref.
   - **Recommendation:** one `RootUpdate` with owner = default branch and the checkpoint without the temp ref (`write_switch_segment`). Same observable result (ref gone, hash printed), one atomic step. State it in the plan as a change of mechanism.
   - RESOLVED: CONTEXT [Research OQ3]: one `RootUpdate` whose owner is the default branch and whose checkpoint leaves the temp ref out. A default branch always exists then: a store with no refs refuses `--commit --temp` (34-06, coordinator option (b)). Built in 34-07.
4. **OQ4: there is no `--read-only` flag on `mount`.** CONTEXT says "`--read-only` on a branch still works". `Cmd::Mount` has no such argument (`cli.rs:50-155`; the only `read-only` text in `cli.rs` is the `stats` doc comment, line 240). **Recommendation:** add none (no requirement needs it); strike the clause when planning.
   - RESOLVED: CONTEXT [Mount target]: `mount` has no `--read-only` flag and gets none. 34-01 and 34-05 add none.
5. **OQ5: success criterion 4 text vs CONTEXT.** The roadmap says a crashed temp ref "is replayed and then reaped at the next mount". CONTEXT (locked, later) says it is replayed, committed, and gets `expires = now + 24 h`, and the pass reaps it when the TTL ends. **Recommendation:** follow CONTEXT; the test shows the temp ref exists with `expires` after the second mount and is removed by the pass once its `expires` is in the past.
   - RESOLVED: CONTEXT [Research OQ5] and [Temp TTL]: replay onto itself, commit, then a 24 h TTL; the pass reaps it when the TTL ends. ROADMAP SC4 and REQUIREMENTS TMP-02 now say this. Built in 34-08.
6. **OQ6: writes of a read-only mount start.** Under OQ1 the mount of a tag may replay and commit (a write) at start; the store header and `docs/user/roots.md` say read-only mounts write nothing. **Recommendation:** say in the docs: a mount of a tag or a pin first replays a log that a crash left, then mounts read-only.
   - RESOLVED: the docs say that a tag or pin mount first replays a log that a crash left (34-05 Task 3), as CONTEXT [Research OQ1] allows.
7. **OQ7: the final hash when stdout is lost** (Pitfall 11). **Recommendation:** document only.
   - RESOLVED: document only (34-07 Task 2: `docs/user/roots.md` says a background daemon prints the line to its own stdout).

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Rust toolchain (`cargo`, `rustc`) | all tests | yes | cargo 1.95.0-nightly (2026-01-30), rustc 1.95.0-nightly | none needed |
| Docker (OrbStack) | optional Linux FUSE check of EROFS | yes | Docker client 29.8.2, context `orbstack` | in-process handler tests |
| `timeout` | shell rules | `~/.local/bin` (per the Phase 33 validation) | not probed | none |
| macOS host FUSE mount | never | not used | n/a | rule: never mount on the host |

**Missing dependencies with no fallback:** none.
**Missing dependencies with fallback:** none.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust libtest; `tempfile`; binary tests through `env!("CARGO_BIN_EXE_slicefs")` (no FUSE mount) |
| Config file | none (workspace `Cargo.toml`, `.cargo/config.toml`) |
| Quick run command | `export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH" && timeout 900 cargo test -p slicefs-cli --test mount_roots_tests </dev/null` |
| Full suite command | `scripts/docker-linux-test/run.sh test` (always pass the mode); `cargo test --workspace` on the host before each commit; `scripts/safety/clippy.sh` |

### Phase Requirements -> Test Map

| Req ID / SC | Behavior | Test Type | Automated Command | File Exists? |
|-------------|----------|-----------|-------------------|-------------|
| MNT-01 / SC1 | `start(root = dev)` mounts dev writable: tree of dev, `meta.owner() == dev`, `RootLock::is_held` while mounted, last `RootUpdate` owner = dev after the start | integration (in-process) | `cargo test -p slicefs-cli --test mount_roots_tests mounts_the_named_branch` | Wave 0 |
| MNT-01 / SC1 | no `--root` mounts the default branch (also after `root set <other> default`) | integration | `... mounts_the_default_branch` | Wave 0 |
| MNT-01 / SC1 | a tag mounts read-only: `config` has `MountOption::RO`, `fs.is_read_only()`, no WAL thread, store tree unchanged after start + `shutdown` + `stop` | integration | `... a_tag_mounts_read_only` | Wave 0 |
| MNT-01 / SC1 | a write on a tag or pin gives `EROFS` through every mutating handler | unit (`handlers`) | `cargo test -p slicefs-cli --lib handlers::read_only` | Wave 0 |
| MNT-01 | `--root` unknown, ambiguous, temp (OQ2): refused before any write | integration | `... root_selector_refusals_write_nothing` | Wave 0 |
| MNT-03 / SC2 | crash on B (`start(root=B)`, write, `flush_wal`, `stop` without `shutdown`), then `start(root=A)`: B has the write, A has not, A's tree unchanged, B's target moved, head owner A | integration | `... crash_on_b_then_mount_a_replays_onto_b` | Wave 0 |
| MNT-03 | matrix of (crashed owner) x (requested): B->A, B->B, B->tag, B->default, A->B, temp->A, owner NIL->A | integration | `... crash_matrix` | Wave 0 |
| MNT-03 | owner attribution after the switch: `start(A)`, write, `stop` (crash), scan says owner A and log non-empty; `start(B)` then replays onto A | integration | `... the_log_after_a_switch_belongs_to_the_new_owner` | Wave 0 |
| MNT-03 | crash points: after the recovery commit before the switch; after the switch; torn switch (tmp file left) | integration (call `recover_pending_log` alone, then `start`) | `... crash_points_of_the_start` | Wave 0 |
| MNT-03 | an offline `root create` beside a pending log, then `mount --root A`: ref kept, log replayed on its owner | integration | `... offline_ref_beside_a_log_then_mount_other_ref` | Wave 0 |
| MNT-03 | `--wal-strategy no-wal` start still writes the switch | integration | `... switch_under_no_wal` | Wave 0 |
| TMP-01 / SC3 | `--commit H --temp`: temp ref (kind temp, parent = H, no `expires`) is the owner; writes work; branch targets and H unchanged; at `shutdown` + `stop` the temp ref is gone, the head owner is the default, the printed final hash is readable | integration | `cargo test -p slicefs-cli --test temp_branch_tests temp_mount_cleans_up` | Wave 0 |
| TMP-01 | not a commit hash / short hash / missing objects: refused, nothing written (`NotACommit`, `TargetUnresolved`) | integration | `... temp_refusals_write_nothing` | Wave 0 |
| TMP-01 | clap: `--commit` without `--temp`, `--commit` with `--root`, `--temp` alone refused | unit (`cli.rs`) | `cargo test -p slicefs-cli --lib cli::tests` | Wave 0 |
| TMP-01 | stdout line and `--json` line of the unmount message | integration (`stop()` report) | `... temp_unmount_message` | Wave 0 |
| TMP-02 / SC4 | `stop` without `shutdown` on a temp mount, then `start(default)`: tail replayed on the temp ref, temp ref has `expires` in `[t0+86400, t1+86400]`, note on stderr | integration | `... crashed_temp_is_replayed_then_gets_a_ttl` | Wave 0 |
| TMP-02 | plant a past `expires`, then `start`: the pass removes it; a held temp ref is not removed | integration | `... ended_temp_is_reaped_unless_held` | Wave 0 |
| TMP-02 | crash between `put_ref(temp)` and the switch: the sweep gives it a TTL | integration | `... orphan_temp_gets_a_ttl` | Wave 0 |
| TMP-03 / SC4 | `root set <temp> kind branch`: kind branch, no `expires`, other kind changes refused, `kind` no longer a property | integration (binary) | `... promote_temp_to_branch` | Wave 0 |
| WR-02 | owner delete with `--force`, mount: temp ref at the detached head with TTL and the note; a store with no refs does not get one; a tag mount does not rescue | integration | `... detached_head_is_kept` | Wave 0 |

### Sampling Rate
- **Per task commit:** the quick command of the task, plus `cargo check --workspace --all-targets </dev/null`.
- **Per wave merge:** `scripts/docker-linux-test/run.sh test`.
- **Phase gate:** full suite green before `/gsd-verify-work`.
- No sleeps: plant past times with the library, do not read the clock in tests.

### Wave 0 Gaps
- [ ] `crates/slicefs-cli/tests/mount_roots_tests.rs`: MNT-01, MNT-03
- [ ] `crates/slicefs-cli/tests/temp_branch_tests.rs`: TMP-01..03, WR-02
- [ ] shared helpers (store with two branches, crash on a ref, plant a ref with a past `expires`): move or copy from `root_commands_tests.rs` (`seeded`, `leave_a_crash_log`) and `pin_expiry_tests.rs` (`plant`, `ref_at`) into `tests/common/mod.rs`
- [ ] `StartArgs`: `root`, `commit`, `temp` fields (it derives `Default`)
- [ ] one confirmation test for assumption A5 (`stop` without `shutdown` leaves the log)
- [ ] optional Linux check of EROFS on a tag mount inside Docker (`scripts/docker-linux-test`); never on the macOS host

## Security Domain

`security_enforcement` is absent in `.planning/config.json`, so it is enabled.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | none: local CLI |
| V3 Session Management | no | none |
| V4 Access Control | yes | the store lock and the per-root flock (`header::lock_write_mount`, `RootLock`); `EROFS` guard for read-only mounts |
| V5 Input Validation | yes | `ObjectKey::from_hex` (66 hex digits, never a prefix), `Registry::resolve` (names and prefixes), `validate_name`, `RefEntry::validate`; clap `requires` / `conflicts_with` |
| V6 Cryptography | no | no new use; object hashes unchanged |
| V12 Files and resources | yes | lock file names come from a parsed `RefId` (`RootLock::path`), never from user text; no path from the selector |

### Known Threat Patterns for this stack

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A control character or a path in `--root` | Tampering | the selector is resolved against the registry; the lock path uses the parsed ID only |
| A raw hash that is not a commit or is half deleted | Tampering | `put_ref` (`NotACommit`, `TargetUnresolved`) before any record |
| Data loss by the switch (deleting a pending log) | Denial of service / Tampering | assert `log.is_empty()` before `write_switch_segment`; always commit after a recovery |
| Silent freeing of a detached head | Denial of service | the WR-02 rescue ref |
| A write on a tag mount that a backend lets through | Tampering | handler `EROFS` guard + read-only chunk store |
| Stale temp ref as a permanent GC root | Denial of service (disk) | the sweep and the TTL |

## Sources

### Primary (HIGH confidence): code and planning files read this session
- `crates/slicefs-cli/src/mount.rs` (start, loaders, stop, run_mount, tests)
- `crates/slicefs-cli/src/roots.rs`, `pins.rs`, `expiry.rs`, `gc.rs`, `rehash.rs`, `header.rs`, `cli.rs`, `main.rs`, `unmount.rs`, `signals.rs`, `fuset_watch.rs`, `fuse_callbacks.rs`, `filesystem.rs` (shutdown, test_destroy, read-only), `handlers.rs`, `oplog.rs`
- `crates/metadata/src/store.rs` (begin_commit, finish_inner, put_ref, del_ref, attach_refs, RefChangeError, RefsInit), `segment/mod.rs` (scan_store, RootState), `segment/switch.rs`, `wal/mod.rs`, `wal/per_op.rs`, `registry.rs` (RefKind, RefEntry, resolve, apply_put, parse_ttl)
- `crates/chunk-store/src/index.rs` (read-only index open)
- `.planning/phases/34-.../34-CONTEXT.md`, `.planning/ROADMAP.md`, `.planning/REQUIREMENTS.md`, `.planning/STATE.md` (WR-02), `.planning/research/SUMMARY.md` (D4, D10, D15), `PITFALLS.md` (P8, P16, P28), `ARCHITECTURE.md` (mount data flow, crash table), `.planning/phases/33-*/33-REVIEW.md`, `33-REVIEW-FIX.md`, `33-VERIFICATION.md`, `33-VALIDATION.md`
- `docs/user/roots.md`, `docs/design/write-log.md`

### Secondary (MEDIUM confidence)
- none (no web source was needed: the phase is internal to the repository)

### Tertiary (LOW confidence)
- the A1 and A2 assumptions above (FUSE-T behaviour, chunk-store open after a crash)

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH, no new package.
- Architecture (recover, switch, reload): HIGH for the code facts; MEDIUM for the three deviations from CONTEXT wording (OQ1-OQ3), which the owner should confirm.
- Pitfalls: HIGH, each one traced to a line.
- Tests: MEDIUM: helper reuse is verified; assumption A5 needs one confirming test.

**Research date:** 2026-11-30
**Valid until:** 2026-12-30 (code of this branch; re-check `mount.rs` line numbers if Phase 35 starts first)

## Docs the plans must update (same PR as the code)

- `docs/user/roots.md`: the paragraph at lines 22-25 ("In this release, `slicefs mount` opens the head of the store...") becomes false; add `--root`, tag and pin mounts, `--commit --temp`, the 24 h TTL, the detached-head note, `root set ... kind branch`, and the read-only start that replays a crash log (OQ6).
- `docs/design/write-log.md`: the owner of a tail, the switch record at mount start and at temp unmount, and the recover-then-switch order.
- `README.md`: no mount flag list found for `--root`; grep before closing the plan.
