---
phase: 34-mount-write-log-owner-and-temporary-branches
reviewed: 2026-12-01T11:34:24Z
depth: deep
files_reviewed: 19
files_reviewed_list:
  - crates/slicefs-cli/src/mount.rs
  - crates/slicefs-cli/src/mount_target.rs
  - crates/slicefs-cli/src/handlers.rs
  - crates/slicefs-cli/src/filesystem.rs
  - crates/slicefs-cli/src/roots.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/main.rs
  - crates/slicefs-cli/src/lib.rs
  - crates/slicefs-cli/tests/mount_roots_tests.rs
  - crates/slicefs-cli/tests/temp_branch_tests.rs
  - crates/slicefs-cli/tests/store_header_tests.rs
  - scripts/docker-linux-test/roots-smoke.sh
  - scripts/docker-linux-test/run.sh
  - docs/user/roots.md
  - docs/user/limits.md
  - docs/design/write-log.md
  - docs/design/store-format.md
  - docs/design/limits.md
  - README.md
findings:
  critical: 1
  warning: 1
  info: 4
  total: 6
  necessity: 0
status: issues_found
---

# Phase 34: Code Review Report

**Reviewed:** 2026-12-01T11:34:24Z
**Depth:** deep (cross-file for the mount start and stop order)
**Files Reviewed:** 19
**Status:** issues_found

## Summary

Scope: the net diff `a549a31..HEAD` (the `plan_head_before` of 34-01), checked against the
`key-files` lists of `34-01..08-SUMMARY.md`. `header.rs` is named in 34-01 and 34-05 but has no
net change in this range. `crates/metadata/src/store.rs` is not changed in Phase 34. I read the
locked decisions in `34-CONTEXT.md` and the pitfalls and threats in `34-RESEARCH.md` and the plans.

**Start and stop order.** I traced the start order (`lock_for_write` -> `scan_for_mount` ->
`check_default` -> `recover_pending_log` -> `resolve_target` -> `refuse_foreign_log` -> rescue ->
`make_temp_ref` -> `open_node_store` -> `switch_head` -> `open_at_head` -> root lock -> expiry
pass -> sweep) and the stop order (`is_shut_down`/`head_commit` -> `drop(fs)` -> `finish_temp` ->
root lock -> `mount.lock` -> store lock) at each crash point. I found no write applied to the
wrong ref: the recovery commits onto the log owner before any switch, and both switch writers
(`switch_head`, `remove_temp`) refuse a non-empty log. The scan folds the offline ref records that
`open_offline` writes, and the switch checkpoint carries them. The lock order is the same
everywhere (store lock, `mount.lock`, own root lock, then try-locks of other refs with a bounded
retry). I found no deadlock.

**GC.** `online_gc.rs` and `gc.rs` are not changed in this range. I checked that:
- a temp mount's commit passes protocol C before the online GC thread starts, and the temp ref
  names it (later, its own commits) in every registry capture;
- the head that a switch leaves stays held by its own ref or by the WR-02 rescue ref;
- a tag or pin mount starts no GC and holds the exclusive store lock, so offline `gc` cannot run
  under it;
- the final commit of a removed temp ref is unnamed on purpose (documented, with the `pin add`
  hint).

The only path I found where GC frees state that a decision promises to keep is CR-01.

**EROFS.** All 12 mutating handlers and `handle_open` (write access mode or `O_TRUNC`) have the
guard before `logged()` and `note_write`. I also checked that:
- every FUSE callback in `fuse_callbacks.rs` goes through one of these handlers;
- reads do not update atime;
- `fsync`/`fsyncdir` only flush the WAL (a read-only mount has none) and never commit;
- `test_destroy` commits nothing when `read_only` is set.

I found no gap.

**Docs.** I grepped every quoted message in `docs/user/roots.md`, `docs/design/write-log.md`,
`docs/user/limits.md` and `docs/design/store-format.md` against `crates/`, and all of them match:
- the `Ref:` line and `Replayed ...`;
- the rescue, sweep and kept notes;
- the `--root <temp>` refusal, the temp refusal table (including `registry change refused: ref
  <id>: target ... is not a commit` / `is not whole in the store`, where a nameless temp ref has
  no ` (<name>)` part);
- `cannot mount <sel>: no ref matches` and `is ambiguous; it matches:`;
- the promote texts, `Chunk store: read-only.`, M15, the no-default text and `is mounted by
  another process`.

No stale `M21` is left. The JSON key order (`final_commit`, `removed`, `temp_branch`) is correct,
because `serde_json` has no `preserve_order` feature here. One error text is missing (IN-03), and
one exception to "a refused mount writes nothing" is not documented (IN-02).

The 34-08 open point is real. It is a **BLOCKER** (CR-01), and the same defect is in the WR-02
rescue ref.

## Critical Issues

### CR-01: The temp-ref and rescue end times use a clock that the code knows is behind, so the 24 h window can be zero

**File:** `crates/slicefs-cli/src/mount.rs:914-916`, `crates/slicefs-cli/src/mount_target.rs:401-419` (sweep), `crates/slicefs-cli/src/mount_target.rs:300-306` with `mount.rs:803` (rescue)
**Issue:** `run_pass` finds `now < registry.high_water()`, sets `clock_behind = true` and returns
without `note_time`. `start` ignores the report and calls `sweep_temp_refs(fs.meta(), store_path, now)`
with the same `now`, which gives `expires = now + 86400`. `rescue_detached_head` reads `Now::read()`
and makes `expires = now.secs + TEMP_TTL_SECS` with no high-water check at all.

When the clock is more than 24 h behind, the end time is already lower than the high-water time.
A common case: a device with no RTC boots at 1970 and mounts before NTP syncs, so the end time is
1970-01-02. When the clock is correct again, the first expiry pass (the next writable mount, any
changing `root`/`pin` command, or offline `gc`) finds the ref ended and removes it at once. The ref
is not the owner, not the default, and not held. The next GC then frees:
- the writes that a crashed temp mount left (sweep), or
- the detached head state (rescue).

This breaks the locked TMP-02 decision ("replay-then-TTL keeps the crashed writes for 24 h instead
of freeing them at once") and the WR-02 rescue promise. With a clock that is behind by less than
24 h, the window gets shorter by that amount. The note on stderr shows a past UTC time, so the
user sees no clear warning. This is not the residual risk that `expiry.rs` documents (a clock
set forward before the first pass): here `run_pass` has just reported that the clock is behind,
and the code uses that clock anyway. No test covers this case.
**Fix:** Do not give an end time while the clock is behind. A temp ref with no end time stays a GC
root, and the sweep of the first start with a correct clock gives it the full 24 h.

Basing the end time on `max(now, high_water)` is **not** enough: `high_water` is the last time the
store was used, not real time. After a store was idle for more than 24 h before the bad-clock
boot, `high_water + 24 h` is also already over.
```rust
// mount.rs, start: skip the sweep when the pass saw a clock behind
let pass = crate::expiry::run_pass(fs.meta(), store_path, now).map_err(|e| format!("expiry at mount start failed: {e}"))?;
if !pass.clock_behind {
    crate::mount_target::sweep_temp_refs(fs.meta(), store_path, now)
        .map_err(|e| format!("the end time of a temporary branch at mount start failed: {e}"))?;
}

// mount_target.rs, rescue_detached_head: no end time when the clock is behind;
// the sweep of a later start with a correct clock gives it one
let behind = now.secs < state.registry.high_water();
let props = if behind { Default::default() } else { [(PROP_EXPIRES.to_owned(), ends.to_string())].into_iter().collect() };
```
The rescue ref is not the owner after the switch, and no process holds its lock, so
`sweep_temp_refs` covers it later. Change `rescue_note` so that it does not print an end time in
that case. Add tests:
1. Raise the high-water time with a pass at `now + 3 days`.
2. Start a writable mount with a planted orphan temp ref (and, in a second case, a detached head).
3. Assert that the ref has no `expires`.
4. Run a pass at `now + 3 days + 1` and assert that the ref is still there.

## Warnings

### WR-01: A failed final commit counts as a clean unmount, so the temp ref can be removed with a stale "final commit"

**File:** `crates/slicefs-cli/src/mount.rs:1006-1012`, `crates/slicefs-cli/src/mount_target.rs:455-467`, `crates/slicefs-cli/src/filesystem.rs:3823-3833`, `5807-5817`, `crates/slicefs-cli/src/fuse_callbacks.rs:215-218`
**Issue:** `Started::stop` passes `fs.is_shut_down()` to `finish_temp` as the clean-unmount flag.
`shutdown()` sets that flag *before* `test_destroy`, and `test_destroy` returns `false` when
`meta.commit()` fails (for example ENOSPC). In that case it also skips `shutdown_wal` and the chunk
store close. `destroy` only prints `commit_ok=false` on stderr (`fuse_callbacks.rs:215-218`), so
`mount()` returns `Ok` and `run_mount` exits 0. `remove_temp` checks only that the on-disk log is
empty and that `head.commit == final_commit`. `head_commit()` moves only on a commit that worked.

These modes reach the removal:
- `--wal-strategy no-wal`: always, because it writes no request records.
- `flush-on-fsync` and `periodic`: when no record since the last commit was written out.
  `BufferedLog` holds records in RAM until an fsync, a timer tick or the buffer cap, and it has no
  `Drop` that flushes (`flush_on_fsync.rs:25-27`: "buffered entries are lost").
- `per-op`: not affected. Its records are on disk, so the scan finds a log and keeps the ref.

On these paths the mount writes the switch to the default branch, removes the temp ref and prints
`temp branch <id> removed; final commit <hash>`. That hash does not hold the last writes, and the
process exits 0. Those writes are lost with these strategies in any case (`docs/user/limits.md`
calls `no-wal` test-only). The defect is the report: it says that the session ended cleanly, it
removes the ref, and it contradicts `docs/user/roots.md:280-283` ("with no final commit" keeps the
ref). The test `a_temp_mount_that_did_not_shut_down_keeps_its_ref` says that "the shutdown flag
decides".
**Fix:** Store the result of the destroy commit and use it as the clean-unmount flag. For example,
add a `final_commit_ok: AtomicBool` that `test_destroy` sets only after `meta.commit()` succeeds,
and pass `fs.final_commit_ok()` in place of `is_shut_down()` in `stop`. Give a cause such as
`the final commit failed` to `kept_note`. Add a test that makes the final commit fail under
`no-wal` and asserts `TempEnd::Kept`.

## Info

### IN-01: The root lock of the mounted ref is taken after the switch, the temp ref and the rescue are written

**File:** `crates/slicefs-cli/src/mount.rs:858-873` (lock) vs `803-819` (writes)
**Issue:** The refusal `ref <id> is mounted by another process; unmount it first` comes after the
rescue `RefPut`, the temp `RefPut` and `switch_head` are durable. Today no other process can hold
that lock while this start holds the exclusive store lock: a ro_compat mount takes the store lock
shared, and `root list` only takes the lock briefly, which the retry absorbs. So the path cannot
be reached now. Phase 35 (`ctl/` commands on a mounted store) may make it reachable. Then a
refused start would already have moved the head owner and left an orphan temp ref.
**Fix:** Take the root lock of the target (for a temp mount, of the new ID right after
`make_temp_ref`) before `switch_head`, or add a comment that ties the order to the
one-mount-per-store rule (#92).

### IN-02: `--hash` is recorded before some refusals, and the docs do not list this exception

**File:** `crates/slicefs-cli/src/mount_target.rs:214`, `crates/slicefs-cli/src/mount.rs:770-793`, `814-815`, `829-830`, `docs/user/roots.md:46-49`
**Issue:** The recovery records `--hash` before it replays. This is deliberate: T-34-10 in
`34-03-PLAN.md` and Pitfall 3 in `34-RESEARCH.md` say that the replayed data must use the hash of
the mount. As a result, a mount with a crash log and a bad, ambiguous or temp `--root` changes the
store's write hash and then fails. `roots.md:46-49` names only the replay as the exception to
"A refused mount writes nothing".

There are two more late refusals that are not part of the recovery:
- `open_node_store` records the hash before `switch_head` reads the target commit
  (`the commit ... of ref ... cannot be read`);
- `select_hash` runs before `load_read_only_at` on the tag/pin path.

Both fail only on a damaged store.
**Fix:** In `roots.md`, add the hash record to the exception sentence ("the replay, which also
records `--hash`"). Optionally, read the target commit before `open_node_store`, and run
`select_hash` after `load_read_only_at`, so that these two late refusals write nothing.

### IN-03: The recovery error `sync after replay failed: <error>` is not in the docs

**File:** `crates/slicefs-cli/src/mount_target.rs:233`, `docs/user/roots.md:138-145`
**Issue:** `roots.md` says that the mount stops "with one of these messages" and lists only
`write log replay failed` and `commit after replay failed`. The code has a third text. When it
occurs, the commit is already on disk and the log is already cut, so the text "keeps the log for
the next mount" is not correct for that case.
**Fix:** Add the third line to the list, with one sentence saying that the replayed state may
already be committed.

### IN-04: `roots-smoke.sh` leaves the daemon running on an early exit, and the tag check does not check the tree

**File:** `scripts/docker-linux-test/roots-smoke.sh:17`, `24`, `31`
**Issue:** `mount_bg` and `unmount_wait` call `exit 1` while the background daemon `$MP` may still
run, with the mount still in place. The container is `--rm`, so this only affects the log of a
failed run. Also, `tag-write-refused` checks only the error text. It does not check that
`$R/mnt/new.txt` is absent after the refused write.
**Fix:** Add `trap 'kill -9 $MP 2>/dev/null; umount -l $R/mnt 2>/dev/null' EXIT`. Add
`step tag-no-file 5 test ! -e $R/mnt/new.txt` before the unmount.

---

_Reviewed: 2026-12-01T11:34:24Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
