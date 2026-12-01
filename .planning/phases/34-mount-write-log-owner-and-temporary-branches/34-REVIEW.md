---
phase: 34-mount-write-log-owner-and-temporary-branches
reviewed: 2026-12-01T11:34:24Z
depth: deep
files_reviewed: 20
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
  - .planning/phases/34-mount-write-log-owner-and-temporary-branches/34-CONTEXT.md
findings:
  critical: 1
  warning: 2
  info: 3
  total: 6
  necessity: 0
status: issues_found
---

# Phase 34: Code Review Report

**Reviewed:** 2026-12-01T11:34:24Z
**Depth:** deep (cross-file for the mount start and stop order)
**Files Reviewed:** 20
**Status:** issues_found

## Summary

Scope: the net diff `a549a31..HEAD` (the `plan_head_before` of 34-01), checked against the
`key-files` lists of `34-01..08-SUMMARY.md`. `header.rs` is named in 34-01 and 34-05 but
has no net change in this range. `crates/metadata/src/store.rs` is not changed in Phase 34.
`34-CONTEXT.md` is listed only as the source of the locked decisions; it is not reviewed
as code.

I traced the start order (`lock_for_write` -> `scan_for_mount` -> `check_default` ->
`recover_pending_log` -> `resolve_target` -> `refuse_foreign_log` -> rescue -> `make_temp_ref` ->
`open_node_store` -> `switch_head` -> `open_at_head` -> root lock -> expiry pass -> sweep) and
the stop order (`is_shut_down`/`head_commit` -> `drop(fs)` -> `finish_temp` -> root lock ->
`mount.lock` -> store lock) at each crash point. I found no write applied to the wrong ref:
the recovery commits onto the log owner before any switch, and both switch writers refuse a
non-empty log. Offline ref records that `open_offline` writes are folded by the scan and carried
in the switch checkpoint. The lock order is the same everywhere (store lock, `mount.lock`, own
root lock, then try-locks of other refs with a bounded retry). I found no deadlock.

EROFS: all 12 mutating handlers and `handle_open` (write access mode or `O_TRUNC`) have the
guard before `logged()` and `note_write`. I checked that every FUSE callback in
`fuse_callbacks.rs` goes through one of these handlers, that reads do not update atime, that
`fsync`/`fsyncdir` only flush the WAL (a read-only mount has none) and do not commit, and
that `test_destroy` commits nothing when `read_only` is set. No gap found.

Docs: every quoted message in `docs/user/roots.md`, `docs/design/write-log.md`,
`docs/user/limits.md` and `docs/design/store-format.md` matches the code text: the `Ref:`
line, `Replayed ...`, the rescue/sweep/kept notes, the `--root <temp>` refusal, the temp
refusals, the promote texts and `is mounted by another process`. The JSON key order
(`final_commit`, `removed`, `temp_branch`) is correct, because `serde_json` has no
`preserve_order` feature here. One error text is missing from the docs (IN-02).

The 34-08 open point is real. It is a **BLOCKER** (CR-01), and the same defect is in the WR-02
rescue ref. The stop also treats "shutdown started" as a clean unmount (WR-01). `--hash` is
written on refusal paths (WR-02).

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
changing `root`/`pin` command, or offline `gc`) finds the temp ref ended and removes it at once.
The ref is not the owner, not the default, and not held. The next GC then frees:
- the writes that a crashed temp mount left (sweep), or
- the detached head state (rescue).

This breaks the locked TMP-02 decision ("replay-then-TTL keeps the crashed writes for 24 h instead
of freeing them at once") and the WR-02 rescue promise. With a clock that is behind by less than
24 h, the window gets shorter by that amount. The note on stderr shows a past UTC time, so the
user sees no clear warning. This is not the residual risk that `expiry.rs` documents (a clock
set forward before the first pass): here the code has the high-water time and still uses the
clock it knows is wrong. No test covers this case.
**Fix:** Base both end times on the larger of the clock and the high-water time. Then the 24 h
start no earlier than the newest time the store has seen:
```rust
// mount_target.rs, sweep_temp_refs
let base = now.max(meta.registry().high_water());
let ends = base + TEMP_TTL_SECS;

// mount_target.rs, rescue_detached_head
let ends = now.secs.max(state.registry.high_water()) + TEMP_TTL_SECS;
```
Another option for the sweep: skip it when `run_pass(..)?.clock_behind` is true. The ref then
keeps no end time and the next start sweeps it. The rescue cannot be skipped, so it needs the
`max`. Add a test: plant a temp ref with no end time, raise the high-water time (a pass at
`now + 3 days`), start a mount, then run a pass at `high_water + 1` and assert that the ref is
still there.

## Warnings

### WR-01: A failed final commit counts as a clean unmount, so the temp ref can be removed with a stale "final commit"

**File:** `crates/slicefs-cli/src/mount.rs:1006-1012`, `crates/slicefs-cli/src/mount_target.rs:455-467`, `crates/slicefs-cli/src/filesystem.rs:3823-3833`, `5807-5817`
**Issue:** `Started::stop` passes `fs.is_shut_down()` to `finish_temp` as the clean-unmount flag.
`shutdown()` sets that flag *before* `test_destroy`, and `test_destroy` returns `false` when
`meta.commit()` fails (for example ENOSPC). In that case it also skips `shutdown_wal` and the chunk
store close. `remove_temp` then checks only that the on-disk log is empty and that
`head.commit == final_commit`.

With `--wal-strategy no-wal`, both checks pass after a failed final commit: no records are written,
and `head_commit()` moves only on success. With `periodic` or `flush-on-fsync` they also pass when
the requests since the last commit are still only in the buffer. `PeriodicWal::drop` only stops its
timer, so it does not flush that buffer. The mount then writes the switch to the default branch,
removes the temp ref and prints `temp branch <id> removed; final commit <hash>`. That hash does not
hold the last writes, and the process exits 0. `docs/user/roots.md:280-283` says that a session
"with no final commit" keeps the ref. The test
`a_temp_mount_that_did_not_shut_down_keeps_its_ref` says that "the shutdown flag decides".
**Fix:** Store the result of the destroy commit and use it as the clean-unmount flag. For example,
add a `final_commit_ok: AtomicBool` that `test_destroy` sets only after `meta.commit()` succeeds,
and pass `fs.final_commit_ok()` in place of `is_shut_down()` in `stop`. Give a cause such as
`the final commit failed` to `kept_note`. Add a test that makes the final commit fail with
`no-wal` and asserts `TempEnd::Kept`.

### WR-02: `--hash` is written to the header on paths that then refuse the mount

**File:** `crates/slicefs-cli/src/mount_target.rs:214`, `crates/slicefs-cli/src/mount.rs:770-793`, `814-815`, `829-830`
**Issue:** `select_hash` rewrites the store header when `--hash` is given. It runs:
- in `recover_pending_log` (through `open_node_store`), before `resolve_target`. A mount with a
  pending log and a bad `--root`, an ambiguous `--root` or a `--root <temp>` records the new hash,
  then fails.
- in `open_node_store` on the writable path, before `switch_head`. A target commit that cannot be
  read (`the commit ... of ref ... cannot be read`) fails after the header changed.
- before `load_read_only_at` on the tag/pin path. A load error fails after the header changed.

34-01 moved `select_hash` after the refusals so that "a refused mount writes no header either".
`docs/user/roots.md:46-49` allows one exception only: the replay of a crash log. Changing the
hash is not part of the replay. The user gets a refused mount and, without notice, a store whose
write hash has changed.
**Fix:** Run the recovery with `hash: None`, so the replay writes with the recorded hash, which is
a valid state for any store. Call `select_hash` once, after `resolve_target`, `refuse_foreign_log`
and the commit read of the target. For the writable path, read the target commit before
`open_node_store` (or split `open_node_store` into the hash record and the open). If the replay
must use the new hash (T-34-10), document this as a second exception in `roots.md` next to the
replay exception.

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

### IN-02: The recovery error `sync after replay failed: <error>` is not in the docs

**File:** `crates/slicefs-cli/src/mount_target.rs:233`, `docs/user/roots.md:138-145`
**Issue:** `roots.md` says that the mount stops "with one of these messages" and lists only
`write log replay failed` and `commit after replay failed`. The code has a third text. When it
occurs, the commit is already on disk and the log is already cut, so the text "keeps the log for
the next mount" is not correct for that case.
**Fix:** Add the third line to the list, with one sentence saying that the replayed state may
already be committed.

### IN-03: `roots-smoke.sh` leaves the daemon running on an early exit, and the tag check does not check the tree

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
