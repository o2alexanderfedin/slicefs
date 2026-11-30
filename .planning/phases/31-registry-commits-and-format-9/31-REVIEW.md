---
phase: 31-registry-commits-and-format-9
reviewed: 2026-11-30T00:00:00Z
depth: standard
files_reviewed: 29
files_reviewed_list:
  - crates/metadata/src/commit.rs
  - crates/metadata/src/registry.rs
  - crates/metadata/src/store.rs
  - crates/metadata/src/gc/mod.rs
  - crates/metadata/src/rehash/mod.rs
  - crates/metadata/src/segment/mod.rs
  - crates/metadata/src/segment/reader.rs
  - crates/metadata/src/segment/writer.rs
  - crates/metadata/src/segment/switch.rs
  - crates/metadata/src/wal/mod.rs
  - crates/metadata/src/wal/per_op.rs
  - crates/metadata/src/wal/buffered.rs
  - crates/metadata/src/wal/flush_on_fsync.rs
  - crates/metadata/src/wal/periodic.rs
  - crates/metadata/src/wal/no_wal.rs
  - crates/metadata/src/lib.rs
  - crates/slicefs-cli/src/mount.rs
  - crates/slicefs-cli/src/gc.rs
  - crates/slicefs-cli/src/online_gc.rs
  - crates/slicefs-cli/src/scrub.rs
  - crates/slicefs-cli/src/rehash.rs
  - crates/slicefs-cli/src/seed.rs
  - crates/slicefs-cli/src/header.rs
  - crates/slicefs-cli/src/filesystem.rs
  - crates/slicefs-cli/src/content.rs
  - crates/slicefs-cli/src/stats.rs
  - scripts/docker-linux-test/crash.sh
  - scripts/power-loss/powerloss.sh
  - scripts/docker-linux-test/verify-phases.sh
findings:
  critical: 0
  warning: 7
  info: 9
  total: 16
  necessity: 1
status: issues_found
---

# Phase 31: Code Review Report

**Reviewed:** 2026-11-30
**Depth:** standard (with cross-file checks on the commit, registry, WAL, GC, rehash and scrub paths)
**Files Reviewed:** 29 (plus a skim of cli.rs, main.rs, fuse_callbacks.rs, upgrade-copy.sh, crash-host.sh, run.sh, gc-memory/*.sh)
**Status:** issues_found

## Summary

Diff range: `007a024..HEAD` on `feat/phase-31-registry`. I checked the locked decisions in 31-CONTEXT.md against the code.

What holds:
- **Commit before root.** The commit object goes through the same `NodeWriter` as the tree nodes. It is synced by `begin_put_sync` / `cs.sync()` before `install_root` writes the `RootUpdate` that names it (store.rs:1287-1380).
- **Head and checkpoint move together.** Every `RootUpdate` carries the whole checkpoint, built under `commit_lock`. `put_ref` / `del_ref` take the same lock, so a ref record never lands between a cut and its root segment.
- **Ref records are durable.** `log_durable` is append + write-out + `flush_and_sync`. `flush_and_sync` settles the segments behind the cut first, under all four strategies. `--wal no-wal` is now `PerOpWal::without_ops`.
- **Reader.** A CRC-valid record that does not decode is `SegmentEntry::Bad`, and replay refuses it.
- **Bounded decode.** The commit decoder checks every length before it reads or allocates, and so does the checkpoint decoder.
- **GC roots.** Every GC path (online exact, online partitioned, offline, `--full`, rehash step 6) and scrub get their roots from `Registry::gc_roots`. It marks each target commit and its tree, never the parents.
- **Registry load failure.** Offline GC, rehash, scrub and mount refuse when the registry does not load.
- **Online-GC skip.** It now reads `registry_epoch`.
- **Snapshot code.** None is left in the source except dead scrub label fields (IN-04).

**No Critical findings: nothing in this diff calls `put_ref` / `del_ref` outside tests.** Four of the warnings (WR-01 to WR-04) are latent: they are defects of the public registry API and the record format, and they become store-bricking or data-losing as soon as Phase 33 wires a caller. They must be fixed before (or as part of) the first caller. Fix them as BLOCKERs then; they are not deferred style items. WR-05 and WR-07 can be reached today on a damaged or hostile store.

## Warnings

### WR-01: The owner ref and the default ref have no guard in `put_ref` / `del_ref`; one call makes the store unmountable

**File:** `crates/metadata/src/store.rs:1440-1461`, with `crates/slicefs-cli/src/mount.rs:253-266` and `crates/metadata/src/registry.rs:341-347`
**Issue:** `put_ref` and `del_ref` accept any id, including the owner ref that `check_head` requires to name the head commit.
- `del_ref(owner)`, then an unchanged-tree commit, or a crash before the next commit: replay applies the `RefDel` after the last `RootUpdate`, and `check_head` refuses with "the owner ref ... is not in the registry". The store cannot be mounted again, and no CLI can repair it.
- `put_ref` of the owner id with another target, then an unchanged-tree commit (store.rs:1297, `Some((c, t)) if t == root_digest` keeps the head `c`): the `RootUpdate` holds owner→X and head `c`. Mount refuses with "the owner ref names commit X, but the head commit is c".
- `del_ref(default)` clears the default without a word (`apply_del`). A later changing commit re-creates the owner as a bare `Branch` with no `name=main` (store.rs:1322-1330), so the default branch is lost for good.

**Scenario (latent; no non-test caller today):** a Phase 33 `ref delete <owner-id>` or `branch reset`, followed by an idle unmount, gives a store that refuses every mount.
**Fix:** refuse changes to the owner ref inside `put_ref` / `del_ref`, under `commit_lock`, with the `refs` lock read:
```rust
let r = self.refs.lock();
if *id == r.owner { return Err(MetaError::Corrupted("the owner ref moves only with a commit".into())); }
if r.registry.default_ref() == Some(*id) { return Err(MetaError::Corrupted("set another default first".into())); }
```
Also, for `put_ref` of the owner id, require `entry.target == head commit`. Otherwise make the next commit write a new commit object even when the tree is unchanged.

### WR-02: `put_ref` never checks its target, and it races a running online GC; a dangling ref then blocks every GC, scrub and rehash

**File:** `crates/metadata/src/store.rs:1440-1450`, `crates/slicefs-cli/src/filesystem.rs:2442-2455`, `crates/metadata/src/registry.rs:365-383`
**Issue:** `put_ref` only runs `validate()` (property limits). It does not read `entry.target`, so a key that is not a commit, or a commit that no root keeps, is accepted. Online GC takes its roots once (`self.meta.gc_roots()` after the gate is released) and then marks and sweeps for a long time. A `put_ref` made after that point, naming a commit that only the old root set reached (for example an older commit that a tag or pin is created on), is not marked. The sweep deletes the commit and its tree. `gc_begin` keeps only objects that are put or read during the GC, and `put_ref` does neither. After that, `Registry::gc_roots` fails with `MissingCommit` on every call. Online GC, offline `gc`, `scrub` (WR-07) and `rehash` all refuse until someone deletes the ref by hand.
**Scenario (latent):** Phase 33 `tag create <old-commit>` runs while the timer GC is in its mark. The tag's tree is freed, and the store's GC is stuck from then on.
**Fix:**
1. In `put_ref`, `read_commit(&mut self.reader(), &entry.target)` and refuse when it fails. This also enforces D3: a target is a commit.
2. Make GC and ref changes exclusive: either hold a `gc_running` guard that `put_ref` waits on, or have `put_ref` register the new target's commit and tree as extra live roots of the running GC, before `commit_lock` is released.

### WR-03: With no write log, ref changes succeed but live in memory only; a detached store with a WAL writes an empty checkpoint

**File:** `crates/metadata/src/store.rs:1465-1477`, `crates/metadata/src/store.rs:587`, `crates/metadata/src/store.rs:1526-1532`, `crates/slicefs-cli/src/mount.rs:226`
**Issue:**
1. `log_registry_change` returns `Ok(())` when `wal_handle()` is `None`. The read-only daemon mode (`load_store_read_only_with`) attaches the registry and never sets a WAL. A `put_ref` / `del_ref` there "succeeds" and is gone at unmount. D1 says ref changes are synced before they return; on this path the caller is told they were.
2. `set_wal` does not require `attach_refs`. A store built by `new` / `load_from_root` and given a WAL commits a `RootUpdate` with owner `NIL` and `Registry::new()`. That checkpoint replaces the registry wholesale on replay: every tag, pin and branch is dropped, and the next GC frees their trees.

**Scenario:** (1) a Phase 33/35 ref command reaches a read-only mount and reports success; the ref is gone after unmount. (2) a future offline tool loads with `load_from_root` + `set_wal` + `commit`, and every ref is erased.
**Fix:** in `log_registry_change`, return an error when there is no WAL: "registry change refused: this store has no write log". Make `set_wal` refuse a detached store (`refs.owner == NIL` with an empty registry when the on-disk state has refs), or take `RefsInit` as a parameter so the order cannot be wrong.

### WR-04: A `RootUpdate` over 64 MiB is written but read back as a torn tail; with a large registry the store silently loses its root

**File:** `crates/metadata/src/segment/mod.rs:386-397` (`frame_record`), `crates/metadata/src/segment/reader.rs:88`, `crates/metadata/src/store.rs:1376`, `crates/metadata/src/registry.rs:386-402`
**Issue:** The reader treats `payload_len > MAX_PAYLOAD` (64 MiB) as a torn tail and stops the segment without an error. The writer (`frame_record`, `write_entry`, `WriteSlot::write`) has no such limit. Nothing limits the number of refs either: the "soft limit about 10k" is not enforced anywhere. One entry can be about 70 KB (64 properties × 1 KiB values), so about 950 such refs, or 10k refs with about 6.7 KB of properties each, give a checkpoint over 64 MiB. `install_root` writes that root segment, syncs it, and deletes every older segment. On the next replay the root record reads as "torn": `scan_store` gives `head: None` and the mount fails with "no committed state found". This is exactly the "torn tail mistaken for a bad record" case, in the reverse direction: a good record this build wrote is read as torn.
**Scenario (latent):** a Phase 33 user adds refs with large `description` properties. One commit later the store has no root.
**Fix:** enforce a limit on the write side, and make an oversize frame a hard error on the read side:
```rust
// frame_record / write_entry / WriteSlot::write
if payload.len() > MAX_PAYLOAD { return Err(io::Error::new(InvalidInput, "record over MAX_PAYLOAD")); }
```
Also add `MAX_REFS` (and a total checkpoint byte cap) checked in `put_ref` before the record is logged. In the reader, an oversize length with a CRC-valid frame should be `Bad`, not `None` (read the bytes in a bounded way, or flag it).

### WR-05: `read_commit` reads the whole value into RAM before it checks that it is a commit

**File:** `crates/metadata/src/commit.rs:159-162`, `crates/metadata/src/store_io.rs:76-80`, `crates/metadata/src/store_io.rs:97-100`
**Issue:** `read_commit` calls `NodeRead::get_node`, which is `get_value`: `FileReader::open`, then `r.read(cs, 0, r.len())`. It allocates the whole logical length of whatever file value the key names, and only then calls `Commit::decode`, which refuses it. A commit is at most `FIXED + 255*33 + MAX_MESSAGE`, about 73 KiB. The keys come from on-disk data: the `RootUpdate` head commit, checkpoint targets and `RefPut` targets. A key that names a file's content (an operator edit, a bug like WR-02, or a hostile store) makes the reader allocate the whole file, which can be GiBs, at mount (`check_head`, mount.rs:242), in every GC (`Registry::gc_roots`), in scrub and in rehash (`collect_old`). This breaks the phase rule "decoders must not over-allocate on hostile input" and the "no whole file in RAM" rule.
**Scenario:** a damaged or edited store with a ref target that names a 20 GiB file: `slicefs scrub` or `mount` tries to allocate 20 GiB and is killed by the OOM killer, instead of reporting "not a commit".
**Fix:** check the length before reading:
```rust
pub fn read_commit(r: &mut impl NodeRead, key: &ObjectKey) -> Result<Commit, CommitError> {
    let fr = FileReader::open(r.chunk_store(), to_id(key)).map_err(|e| CommitError::Missing { key: *key, reason: e.to_string() })?;
    if fr.len() > MAX_COMMIT_BYTES as u64 { return Err(CommitError::Bad(format!("object of {} bytes", fr.len()))); }
    ...
}
```

### WR-06: The online-GC skip reads the root and the registry epoch after the GC, so a ref change during the GC is hidden

**File:** `crates/slicefs-cli/src/online_gc.rs:296-319`
**Issue:** `last_root` and `last_epoch` are read after `run_once` returns (lines 315-316), but the roots of that GC were taken near its start (`gc_start_with`). Suppose a `del_ref` (epoch N→N+1) lands after the roots were taken. The GC kept the deleted ref's tree, and `last_epoch` is recorded as N+1. If that GC was the recheck GC (`rechecked == unchanged == true`, for example a GC requested in steady state), the next due GC sees `is_unchanged(...) == true` and `skip_due_gc(true, true)`. It skips, and keeps skipping until some other change. The data of the deleted ref is never freed by the timer. This is the PITFALLS P12 case that the epoch was added to cover. The same race applies to `last_root` with a commit during the GC.
**Scenario (latent for refs; no caller today):** `slicefs gc` on a mounted store at the same time as a tag delete: the space of the tag is not reclaimed until the next file system write.
**Fix:** read `(current_root(), registry_epoch())` before `run_once`, at the same time as the roots, or return them from `gc_start_with`. Store those as `last_root` / `last_epoch`. A change made during the GC then counts as "changed".

### WR-07: Scrub refuses to run when one ref commit is missing or damaged, instead of reporting it

**File:** `crates/slicefs-cli/src/scrub.rs:404-407`
**Issue:** `state.gc_roots(&mut io).map_err(|e| format!("scrub could not run: {e}"))?` ends the scrub at the first ref whose commit cannot be read. GC must refuse in this case. Scrub is the tool that finds and reports damage. One bit-rotted commit object now hides every other finding of the store (the live tree, the other refs), and the result is an error, not a report with `corrupted_roots`. The head commit is treated differently: it is pushed without a read, so if it is damaged, scrub reports it as a bad object. So scrub gives different results for the same kind of damage.
**Scenario (reachable today):** one sector under a tag's commit object goes bad. `slicefs scrub` prints "scrub could not run: ref ...: its target commit ... cannot be read" and does not check the 2 TB live tree at all.
**Fix:** in scrub, walk the registry yourself without failing. Record each unreadable target commit as a finding (bad object, with the ref id) and add the rest through `GcRoots::push_commit`. Or add a `Registry::gc_roots_lenient(found: &mut dyn FnMut(RefId, ObjectKey, String))` beside `gc_roots`, so that scrub still uses the one root function.

## Info

### IN-01: Acceptance gates that are true only because of text, or that do not hold at HEAD

**File:** `crates/slicefs-cli/src/mount.rs:231`, `crates/metadata/src/store.rs:1472`, `crates/slicefs-cli/src/cli.rs:67-68`
**Issue:**
- 31-08 gate `grep -c "read_commit(" mount.rs >= 2` passes only because the `check_head` doc comment contains `` `read_commit(head.commit)` `` (line 231). There is one real call (line 242). Both loaders do call `check_head` (lines 151 and 224), so the behavior is there. The gate itself proves nothing.
- 31-04 gate `log_durable(` ≥ 2 in store.rs: there is 1 (line 1472). This is disclosed in 31-04-SUMMARY note 3.
- 31-04 gate "commits and ref changes are still written and synced" in cli.rs: 0 hits, because the help text wraps between lines 67 and 68. This one is not disclosed.

**Fix:** replace these text greps with behavior tests (one exists: `a_pruned_parent_mounts_and_scrubs_clean`). Remove the gate-driven wording in the doc comment, or keep it but do not count it.

### IN-02: Orphaned doc comment glued onto `set_parent`; stale "background GC" comments

**File:** `crates/metadata/src/store.rs:698-703`, `crates/metadata/src/store.rs:1396`
**Issue:** The doc of a deleted function ("Return the last committed root digest ... Used by the background GC thread") now starts the rustdoc of `set_parent`. Line 1396 says "Update last_root so background GC can use it", but background GC was deleted in 31-03.
**Fix:** delete lines 698-700, and reword line 1396 to say that the online-GC skip reads it.

### IN-03: Stale comment in `WriteLogRecords::next`

**File:** `crates/metadata/src/segment/mod.rs:330-332`
**Issue:** "(an EOF marker, a bad root): the span ends here". A root that does not decode is now `SegmentEntry::Bad`, not `None`, and is handled at line 329.
**Fix:** "(an EOF marker or a torn record that pass 1 also saw as the end)".

### IN-04: Dead snapshot fields in the scrub report

**File:** `crates/slicefs-cli/src/scrub.rs:170-174`, `crates/slicefs-cli/src/scrub.rs:194-197`, `crates/slicefs-cli/src/scrub.rs:218-223`
**Issue:** `FileUse.root` is documented as "`live` or `snapshot`", and `version` as "the snapshot version". No code path now makes anything other than `LIVE` (version `None`), so `version` is always `null` in the JSON. The fields stay public JSON schema with no producer. 31-10 deferred per-ref labels to Phase 36.
**Fix:** update the doc to "`live` (per-ref labels: Phase 36)". Remove `version` when Phase 36 changes the schema.

### IN-05: Garbled or contradictory comments in a script and in content.rs

**File:** `scripts/docker-linux-test/crash.sh:252-253`, `crates/slicefs-cli/src/content.rs:30-33`
**Issue:** crash.sh says "scrub, stats, the\n# and gc." (words left from the snapshot removal). In content.rs, `require_store`'s doc says the commands "(gc, seed and rehash) call it", then "`seed` and `mount` ... do not call it". seed does not call it.
**Fix:** "scrub, stats and gc."; "(gc and rehash)".

### IN-06: System-level crash and power-loss tests lost their second-root coverage

**File:** `scripts/power-loss/powerloss.sh:13-110`, `scripts/docker-linux-test/crash.sh:191-330`, `scripts/docker-linux-test/verify-phases.sh:240`
**Issue:** The snapshot was the only non-head root in crash.sh (snapshot compare after GC), powerloss.sh (rehash of two roots under power loss) and verify-phases (dedup across roots). They were removed with no tag-based replacement. So no by-hand system test now checks that a registry root survives a crash plus GC, or a rehash under power loss. The unit and integration tests in `registry_gc_tests.rs` cover all four ref kinds through each GC path, but not under LazyFS or kill rounds. powerloss.sh also now decides old/new only by the count of other-hash objects.
**Fix:** when Phase 33 adds a tag command, put a tag back into powerloss.sh (and into crash.sh every N rounds). Until then, record the gap in the Phase 36 plan.

### IN-07: Rehash walks the registry a second time beside `gc_roots`

**File:** `crates/slicefs-cli/src/rehash.rs:215-242`
**Issue:** `collect_old` repeats the root collection (the head plus every ref target, read and decoded) to build the rewrite set. GC in rehash correctly uses `Registry::gc_roots`. If `gc_roots` gains a root later (for example frozen captures in Phase 32), rehash will not rewrite it. GC will then keep the old-hash objects, and the "no root changed" report will be wrong. This is not a safety bug today.
**Fix:** derive `Old` from the `GcRoots` result: commit keys are `file_roots`, trees are `meta_roots`. Read only those commits again to get their parents.

### IN-08: A failed `put_ref` / `del_ref` can still reach the disk

**File:** `crates/metadata/src/store.rs:1465-1477`, `crates/metadata/src/wal/per_op.rs:282-300`
**Issue:** `log_durable` can fail after the record was written into the kernel (the `sync_all` fails, or the settle of the segments behind the cut fails). The in-memory registry is not changed and the caller sees an error. After a crash before the next commit, replay applies the record anyway. For example, a "failed" tag delete deletes the tag. This is the usual ambiguity of an fsync failure, and the next commit's checkpoint resolves it. Still, the doc says "a failed write ... changes nothing", which is not true on disk.
**Fix:** change the doc to "the change may or may not survive a crash before the next commit". Or apply the change in memory when the write succeeded but the sync failed, so memory and disk agree.

### IN-09: Generality without instantiation: the no-cut branch of `finish_inner`

**File:** `crates/metadata/src/store.rs:1384-1393`
**Category:** necessity
**Issue:** The `None` arm (log the `RootUpdate` with `log_wal_entry`, then `rotate`) runs only for a strategy whose `cut()` returns `None`. All four real strategies return `Some` (per_op.rs:225, buffered.rs:212 via flush_on_fsync/periodic). The only other one, the test-only `NoWal` unit struct (no_wal.rs), writes nothing on `log_mutation` or `rotate` (trait default, wal/mod.rs:137). So this arm now logs a full checkpoint into a sink that drops it. It is not dead code: in-memory tests run it.
**Fix:** this is a scope decision for a human: either delete the arm (treat `None` as "no log: nothing to install"), or keep it with a comment that names the one strategy that reaches it.

## Fix Status

Fixed on 2026-11-30 on `feat/phase-31-registry`, in the main checkout (no worktree). Each fix has its own commit and, where practical, a regression test that failed before the fix. `scripts/docker-linux-test/run.sh test` passed after the last fix: 99 test binaries, 2051 passed, 0 failed, 15 ignored.

| Finding | Status | Commit | Note |
|---------|--------|--------|------|
| WR-01 | fixed | `f0bc963` | `put_ref`/`del_ref` return `RefChangeError`. `OwnerRef`: delete of the owner ref, or a put of it at a commit other than the head. `DefaultRef`: delete of the default ref (a later phase adds `--force`). No CLI. |
| WR-02 | fixed (part 1) | `e15439c` | `put_ref` reads the target with `read_commit` and refuses with `NotACommit`. |
| WR-02 | deferred | Phase 32 | Part 2, the race of `put_ref` with a running online GC, is GC-02. Phase 32 owns it (frozen capture plus publish-then-verify). |
| WR-03 | fixed | `9c12b97` | No write log: `NoWriteLog`. A store from `load_from_root` is not attached until `attach_refs`: a commit with a write log is refused, and a ref change gets `NotAttached`. |
| WR-04 | fixed | `e018f2e`, `1f8dccb` (test lint) | The writer refuses a payload over `MAX_PAYLOAD` with `RecordTooLarge` (inner error of an `InvalidInput` `io::Error`). The root and rotate segments check before the file is made. `put_ref` caps: `MAX_REFS` = 16,384 (`TooManyRefs`) and `MAX_CHECKPOINT_BYTES` = 32 MiB, half the record limit (`CheckpointTooLarge`). The count cap alone cannot bound the record (about 960 refs at the property limits fill 64 MiB), so both caps apply. The reader is unchanged. |
| WR-05 | fixed | `919dd15` | `read_commit` opens the value, checks its length against `MAX_COMMIT_BYTES` (about 73 KiB), and refuses a larger object before it reads any byte. |
| WR-06 | fixed | `091ef85`, `3d419b8` | `DictMetadataStore::gc_roots_at` gives the head tree and the epoch under the same lock as the roots. `gc_start_with` keeps them. The GC thread takes them after `run_once`. A GC that took no roots leaves no state, so the next GC runs. One run can take roots more than once (the exact try, then the partitioned fallback); the first take of the run is kept. |
| WR-07 | fixed | `8f62f68` | Scrub uses `Registry::gc_roots_lenient`. A target that cannot be read goes to the verify pass and is reported as damage. A target that is there but is not a commit is an error line with the ref id. The other roots are still checked. The JSON shape is the same. |
| IN-01 | fixed (doc only) | `1f60548` | Removed the `read_commit(head.commit)` text from the `check_head` doc. Skipped: replacing the other text gates with behavior tests. |
| IN-02 | fixed | `1f60548` | Removed the orphaned doc on `set_parent`. The `last_root` comments now name the online-GC skip. |
| IN-03 | fixed | `1f60548` | |
| IN-04 | fixed (doc only) | `1f60548` | The `FileUse` docs no longer name snapshots. `version` stays in the JSON until Phase 36. |
| IN-05 | fixed | `1f60548` | |
| IN-06 | skipped | - | Needs the Phase 33 tag command. Record the gap in the Phase 36 plan. |
| IN-07 | skipped | - | Not cheap; it is not a safety bug today. |
| IN-08 | fixed (doc only) | `1f60548` | The docs of `RefChangeError` and `log_registry_change` now say that a failed sync may leave the record on disk. |
| IN-09 | skipped | - | A necessity finding: the scope is a decision for a human. |

---

_Reviewed: 2026-11-30_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
