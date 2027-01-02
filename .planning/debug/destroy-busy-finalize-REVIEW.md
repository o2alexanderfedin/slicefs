---
phase: debug-846-847-destroy-busy-finalize
reviewed: 2026-12-27T04:55:43Z
depth: deep
files_reviewed: 8
files_reviewed_list:
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/oplog.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/patient_wait_tests.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - docs/design/write-log.md
  - docs/releases/whats-new.md
  - docs/user/config.md
findings:
  critical: 2
  warning: 4
  info: 5
  total: 11
  necessity: 1
status: issues_found
audit_acknowledged:
  milestone: v2.10
  at: 2027-01-02
  status: issues_found
---

# Debug #846 / #847: Code Review Report

**Reviewed:** 2026-12-27T04:55:43Z
**Branch:** `fix/destroy-busy-finalize`, head `18505aef`, diff `origin/develop...HEAD` (develop `254aba85`)
**Depth:** deep
**Files Reviewed:** 8 (plus the `.planning/debug/` session file, red log and mutation log, read as evidence)
**Status:** issues_found

## Summary

The main #846 path is right for `per-op`, `flush-on-fsync` and `periodic`. When a finalize fails, `test_destroy` stops, syncs the log and returns false. `StopReport.final_commit_failed` is then true, and the mount exits with code 1. This is the same for a FUSE unmount, a `--tar` mount and a joined mount. No committer runs after the destroy: the timer, `root commit`, the file fence and `commit_now` all check `is_shut_down`. `finalize_locked` has one caller, so release, flush, fsync, rename/unlink and the timer do not change.

Two problems block the merge:

1. **CR-01:** With `--wal-strategy no-wal` the fix makes the loss much larger. Before, one file lost its tail. Now every change since the last commit is lost, and the message promises a replay that cannot happen.
2. **CR-02:** The #847 guard treats any `getattr` error as "the inode is gone". A store read error on the inode tree node skips the truncate again, which is the same loss as #847.

The warnings are about these cases: a write log that has already failed, a finalize error that never ends (the branch cannot mount again), the pre-existing `Op::Write` and `Op::Setattr` arms that have the same error-as-gone shape, and an e2e test that kills the #847 mutation only through its error text.

Store format 11 does not change: no encoder, record or layout code is in the diff. The diff adds no `static`, `OnceLock` or global. The new tests use `ManualClock`. The real-time waits are only the established `// real time: event poll` and watchdog patterns. No timeout or retry was raised.

## Narrative Findings (AI reviewer)

## Critical Issues

### CR-01: `no-wal`: a failed finalize at unmount now loses every change since the last commit, and the message promises a replay that cannot happen

**File:** `crates/slicefs/src/filesystem.rs:6594-6612` (also `crates/slicefs/src/mount.rs:1005`, `crates/metadata/src/wal/mod.rs:292`, `crates/metadata/src/wal/per_op.rs:28-33`)

**Issue:** `--wal-strategy no-wal` is `PerOpWal::without_ops` (`wal/mod.rs:292`). It drops every `Op` record, so the write log never holds requests. The fix returns false before `meta.commit()` for every WAL strategy. With `no-wal`:

- Before the fix, the final commit kept every other file and every namespace change (create, rename, unlink, setattr). Only the dirty bytes of the one failed file were lost.
- After the fix, no commit is made, and the log is empty. Every change since the last commit is lost, for all files. With `--commit-interval 0` ("only at unmount", `cli.rs:283`), that is the whole session.
- The stderr line (`filesystem.rs:6603`: "the next mount replays the write log") and the `StopReport::result()` text (`mount.rs:1005`: "the next mount replays a write log that the mount left") are both false for `no-wal`.
- `config.md` says only "except `no-wal`". It does not say that the result is a larger loss. `write-log.md` and `whats-new.md` do not mention `no-wal` at all.

**Failing scenario:** Mount with `--wal-strategy no-wal --commit-interval 0`. Create 100 files, then keep one file open. Unmount while the store is busy (no upload ends for `stall_limit`). `test_destroy` returns false and the process exits 1. The next mount shows none of the 100 files. On develop, 99 files and the namespace would be in the head.

No test covers this. All new e2e tests use `per-op` or `flush-on-fsync`.

**Fix:** This needs an owner decision, because each option has a cost:

- (a) Keep the commit when the log records no requests. Add `DictMetadataStore::wal_records_ops()` (true unless `without_ops` or no WAL). When it is false, go on with the other files, make the final commit, print the lost inode, and still report failure (exit 1). The committed inode of the failed file can read `EIO` (see test 1 of #846). Truncate it to the stored part, or name it in the message.
- (b) Keep the no-commit rule for `no-wal` too, but print the real result ("`no-wal`: the changes since the last commit are lost") and document it in `config.md`, `write-log.md` and `whats-new.md`.

```rust
if let Err(e) = self.finalize_locked(&cell, &mut g) {
    drop(g);
    if !self.meta.wal_records_ops() {
        eprintln!("[{}][FUSE] destroy: could not write open file ino={}: errno {e}; no-wal: its unstored bytes are lost", ts(), cell.ino);
        lost = true;          // go on; commit below; return false at the end
        continue;
    }
    // ... the current per-op / buffered path ...
}
```

### CR-02: #847 guard: any `getattr` error counts as "the inode is gone", so a store read error drops the truncate again

**File:** `crates/slicefs/src/oplog.rs:439` (the root cause is shared with `filesystem.rs:6175` and `metadata/src/store.rs:854-856`)

**Issue:** The new arm skips the truncate when `fs.test_getattr(*ino).is_err()`. `test_getattr` → `meta.get_inode` → `load_meta` → `inodes.read(&self.trees, &ino)?` (`store.rs:855`). For a cold inode this is `prolly::get_in` on store nodes (`pmap.rs:390`), which can return a tree I/O error (`tree_err`) or `Corrupted`. Only `MetaError::NotFound` means "gone". At the start of a mount, every inode is cold, so the read is real store I/O.

**Failing scenario:** The log holds `Truncate{ino}` and then `Write{ino, 0, 3000 B}`. At replay, the read of the inode's tree node fails two times in a row (for example S3 GET errors, or a backend that is down for a short time). The first failed read is in `open_logged`, which maps it to `ENOENT` (`filesystem.rs:6175`). The second is the guard's `test_getattr` (`oplog.rs:439`), and the arm counts the record as skipped. (One failed read alone is safe: the guard read then works, and the arm returns `Err`.) Then the read works again. The open of the next record succeeds, the write goes on the old bytes, the replay ends `Ok`, and `recover_pending` commits and covers the log. This is the #847 result (old size, old tail), through the guard that this branch adds.

**Fix:** Test for `NotFound` only. Any other error stops the replay:

```rust
_ if matches!(fs.meta().get_inode(*ino), Err(MetaError::NotFound(_))) => {
    self.stats.skipped += 1;
    return Ok(());
}
_ => return Err(bad("truncate")),
```

Add a unit test with a `get_inode` that gives a non-`NotFound` error (a fault hook on the inode tree read). It must fail the replay. Also add a mutation that changes `NotFound` back to `is_err()`. For the pre-existing arms with the same shape, see WR-03.

## Warnings

### WR-01: After a failed write-log append, the destroy now drops both the commit and the buffered records, but the commit was the only way back

**File:** `crates/slicefs/src/filesystem.rs:6608-6611`; `crates/metadata/src/store.rs:535-540`, `store.rs:632-638`

**Issue:** `flush_wal` returns `Err` at once when `wal_fail_seq != wal_fail_cleared`, before `flush_and_sync`. `note_wal_failure` says that the RAM state is right and that the next commit is the way back (`store.rs:632-634`; `journal.rs:186-187`: "A failure is cut too: the commit is the way back"). After such a failure, the new destroy path:

- makes no commit,
- does not drain the records that `flush-on-fsync` and `periodic` hold in RAM (the guard returns first), and
- returns false, with a message that says the next mount replays the log.

The log already has a hole. Before the fix, the final commit kept the full RAM state, except the one failed file.

**Failing scenario:** The disk of `--local-dir` has a write error, so one append fails (`wal_fail_seq` += 1). Later the S3 store is busy at unmount and a finalize fails. `flush_wal` gives the "earlier append failed" error, nothing is drained, and no commit is made. The next mount replays a log with a hole: later records of a missing create are skipped, or they stop the mount. On develop, the commit would have saved every request since the last commit.

**Fix:** When `flush_wal` fails on this path, do not rely on the log. Fall back to the commit for the other files, the same as option (a) of CR-01, and exit 1 with the lost inode named. As a minimum, call `shutdown_wal()` (it has no `wal_fail_seq` guard and drains the RAM records) before `flush_wal`. Also print that the log is incomplete. Do not print that the next mount replays it.

### WR-02: A finalize error that does not go away makes the branch impossible to mount, and the user gets no hint or way out

**File:** `crates/slicefs/src/filesystem.rs:6594-6611`, `crates/slicefs/src/oplog.rs:444`, `crates/slicefs/src/mount.rs:327`

**Issue:** The fix assumes that the error clears up (a busy store). Some finalize errors do not clear up. For example, a rebase step reads the base content of the file (`step_io` → `OverlaySource::new` / `content::splice` on `src.base`, `filesystem.rs:3551-3553`, mapped to `EIO`). A missing or bad base chunk then gives `EIO` each time. The cycle is then:

1. The unmount makes no commit and exits 1.
2. The next mount replays the log, and `Replayer::finish` releases the file.
3. The finalize fails again, so the replay fails (#792 rule) and the mount start fails.
4. Steps 2 and 3 repeat on every later mount.

On develop, the same error lost the tail of one file, and the branch stayed usable. No command or flag drops or skips a write log (a grep of `slicefs-cli/src` and `docs/user` finds none). The messages also do not help. The truncate message is `write log record N (truncate) did not replay: Truncate { ino: 3 }`, with no errno and no note that a busy store is the usual cause and that a new try can work. The debug file lists this as a blind spot, but nothing in the code or the docs handles it.

**Fix:**
- Keep the errno in the replay errors: `bad` with the `OpenResult::Error(e)` value.
- Add to the mount-start error a line that says the log stays, that a busy store clears up and a new try can work, and what to do when it does not.
- Document a way out (for example, a read-only mount of the head, or a command that saves the log aside and drops it), or file an issue for it before release. Phase 71 D-28/D-10 plans retries, not a way out.

### WR-03: The `Op::Write` and `Op::Setattr` replay arms have the same error-as-gone shape (pre-existing), and the debug file says the wrong thing about them

**File:** `crates/slicefs/src/oplog.rs:405-410`, `oplog.rs:376-383`; `crates/slicefs/src/filesystem.rs:6175-6176`

**Issue:** The debug file (Evidence at 03:05) says: "`handle_open(O_RDWR)` fails only with ENOENT (open_write with trunc=false does no I/O), so 'skipped' is right". The ENOENT comes from `open_logged`, which returns `ENOENT` for any `get_inode` error (`filesystem.rs:6175`), and `get_inode` does tree I/O (see CR-02). So the `Op::Write` arm counts a store read error as a gone inode and drops the write. The `Setattr`/`Setxattr`/`Removexattr` guard (`oplog.rs:380`) uses `test_getattr(..).is_err()` in the same way. A failed read at replay then drops acknowledged bytes or a size change, and the commit after the replay covers the log. The trigger is the same as in CR-02. This code is older than the branch, but it is the same class of bug as #847, and the branch's own reasoning missed it.

**Fix:** In `open_logged`, map only `MetaError::NotFound` to `ENOENT`, and map other errors with `meta_error_to_errno`. In the replay arms, skip only on `ENOENT`/`NotFound` and return `Err(bad(..))` for any other open or getattr error. Open a separate issue if this is not in scope for this PR.

### WR-04: The #847 e2e test does not show the data loss; it kills M6 only through its error text

**File:** `crates/slicefs/src/mount.rs:4976-5111` (test `a_busy_truncate_in_a_replay_keeps_the_log_and_the_next_start_reads_the_new_content`); evidence: `.planning/debug/destroy-busy-finalize-mutations.log:222-249`

**Issue:** Under M6 (the #847 fix undone), this test gives `recovery ... Err("... the release of inode 3 at the end of the write log did not replay: errno 5"); next start: 3000 bytes, new=true`. In this rig the store is still busy at the final release, so the #792 rule keeps the log and the content comes out right. The test fails only because the message must contain "truncate". The doc comment says "Before #847 it skipped the truncate, wrote the new bytes on the old ones, and the commit of the replay kept the old size", but the test does not show that. The integration test `a_busy_truncate_in_a_replay_fails_the_replay` does show the loss (`size=Ok(1048576)` under M6), so the fix has coverage. But the e2e level, which the owner requires, proves only a message.

**Fix:** Free the disk before the release at the end of the replay, so under M6 the replay ends `Ok` and the next start reads 1 MiB of old data. Then assert the content, not only the text. Or change the doc comment to say what the test proves. Run M6 again and record the result.

## Info

### IN-01: The log is synced only after the finalize gave up, up to one stall limit later

**File:** `crates/slicefs/src/filesystem.rs:6589-6611`

**Issue:** For `flush-on-fsync` and `periodic`, the records stay in RAM until `flush_wal` runs, and it runs only after the finalize waited `stall_limit` (60 s default). A stop with a short grace time (Docker: 10 s, then SIGKILL) kills the process in that wait, and the buffered records are lost. This is within the crash contract of those strategies ("can lose up to the last 4 MiB of records"), and develop behaves the same. But on this path the fix makes the log the only copy.
**Fix:** Call `self.meta.flush_wal()` once at the start of `test_destroy`, before the loop. It costs one sync, and the commit or the abort path syncs again anyway.

### IN-02: Docs facts that do not match the code

**File:** `docs/user/install.md:122`, `docs/user/config.md:108`, `docs/design/write-log.md:247-253`
**Issue:**
- `install.md:122` still says that the stop "makes the last commit ... and exits with code 0". On a busy store it now makes no commit and exits 1.
- `config.md:108` says "If the store of an open file at the unmount gets **this** error" (the slot-wait busy error). The code stops at **any** finalize error (`filesystem.rs:6594`).
- `write-log.md` does not mention `no-wal` (see CR-01).
- For an `s3://` store the log is in `--local-dir` of this machine (`config.md:112`). "The next mount replays the log" is true only for a mount on this machine with the same `--local-dir`. The message and the docs do not say this.
**Fix:** Update the three pages, and add "on this machine (`--local-dir`)" to the message for a store at a URL.

### IN-03: Necessity: generality without instantiation. Keeping the cell dirty "so a later call can try again"

**File:** `crates/slicefs/src/filesystem.rs:2438-2443`, `filesystem.rs:6573-6576`
**Category:** necessity
**Issue:** The doc says "the file stays dirty, so a later call can try again". No production path calls `test_destroy` twice. `shutdown()` runs once from `MountedFs::destroy` (`fuse_callbacks.rs:417`) or `tar_destroy_hook` (`mount.rs:2096`), and `Started::stop` does not call it again. Then `Started::stop` drops the file system. In a store process with several mounts the process lives on (`host.wait_end()`), but this mount's file system is gone. Only the two tests call it a second time. The mutation log agrees: M3 (retire on error) is killed only by those second-destroy asserts, and all three e2e tests stay green under M3. `shutdown` is `pub`, so an embedder could call it twice. That is why this is Info and not Warning. The change does no harm.
**Fix:** None needed. Either say in the doc comment that retry is for embedders only, or drop the claim.

### IN-04: The abort paths of `destroy` lose the buffered records but say the log replays (pre-existing)

**File:** `crates/slicefs/src/fuse_callbacks.rs:396-414`
**Issue:** When workers or parked requests do not drain within `DRAIN_WAIT`, `destroy` prints "the write log replays at the next mount" and calls `std::process::abort()` before `shutdown()`. With `flush-on-fsync` or `periodic`, the records in RAM are lost. This is outside the diff, but the task asks about every unmount path.
**Fix:** Call `self.fs.meta().flush_wal()` (ignore its error) before each `abort()`.

### IN-05: After a failed final commit, the writer lease is given back, unlike after a crash (pre-existing)

**File:** `crates/slicefs/src/mount.rs:1746` → `crates/chunk-store/src/engine.rs:1076-1085`
**Issue:** `drop(fs)` in `Started::stop` drops the `ChunkStore`, and its `Drop` closes the writer, which gives the lease back. After a crash, the lease stays (`config.md:98`). Now that #846 uses the log on purpose, a mount from another host with `--branch <this branch>` can take the branch at once and work from the old head without this machine's local log. A later mount on this machine then has an old log for a head that moved. Not checked: whether the replay pairs the journal with the head and refuses it (`note_replayed`, the cut in `commit_head`), or applies it.
**Fix:** Owner decision. Either keep the lease (do not close the writer) when the final commit was skipped with a pending log, or document the case.

## Checked and found right

- **Exit code chain:** `test_destroy` false → `shutdown` stores `final_commit_ok=false` → `Started::stop` gives `final_commit_failed = shut_down && !committed` → `StopReport::result()` Err → `run_mount` returns it (exit 1). For a joined mount, `mount.rs:2802-2806` passes it on. For a temp mount, `remove_temp` keeps the temp ref (`mount_target.rs:269-271`). For `--tar`, the hook ignores the result, but `Started::stop` reads `final_commit_ok` of the same `fs`.
- **Read-only and follow mounts:** `test_destroy` returns true before the loop, and nothing is written. A follow mount needs `--read-only` (`mount.rs:1134`), so it takes this path too.
- **A replay that keeps failing:** `recover_pending` returns `write log replay failed: ...` (`mount.rs:327`) after `shutdown_wal`. `run_mount` gives the error to `cmd::fail(json, "mount", &e, 1)` (`slicefs-cli/src/cmd/mount.rs:23-24`), so the exit code is 1. A replay appends nothing to the journal (`log_append` returns `None` while `replaying` is set, `filesystem.rs:2153-2156`), so each failed start leaves the same log, and nothing is damaged. The lease is given back by the same `ChunkStore` drop as in IN-05; this was not traced through every start error path. The message and the way out are in WR-02.
- **No commit after the destroy:** `commit_timer::commit` checks `is_shut_down` before and under the gate (`commit_timer.rs:97,116`). The file fence checks it (`fuse_callbacks.rs:212`). `ctl` (`root commit`) is stopped before the destroy (`stop_ctl` in `shutdown`). `collector.rs` makes no commit.
- **Relog invariant:** `commit_cut_begin_with` logs again the pending writes and the overlay extents after each cut, so at destroy the uncovered log holds every byte of a dirty cell for `per-op` and the buffered strategies.
- **`meta.commit()` Err path (no `flush_wal`):** `begin_commit_with` cuts first, and `JournalLog::cut` writes out the held records into the journal (`journal.rs:184-190`). A process exit keeps them, and only a power loss can lose records that no fsync synced (within the contract).
- **`flush_wal` per strategy:** `per-op` → `JournalLog::sync`. `flush-on-fsync` and `periodic` → `BufferedLog::flush_and_sync` (drain, then sync). This is right, apart from the guard in WR-01.
- **Test hook in `rebase_step`:** `forced_fail` is placed after the I/O and before the publish, the same as a real step error. Its only caller is `destroy_steps`, so the unlocked-step tests do not change.
- **Mutations M0-M2, M4, M5, M7:** they are the right ones, and each one kills a rule of the fix in a test that checks data or a commit. Missing: a mutation and test for `no-wal` (CR-01), for a non-`NotFound` read error (CR-02), and for `periodic` (it shares `BufferedLog` with `flush-on-fsync`, so the risk is low).

---

_Reviewed: 2026-12-27T04:55:43Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
