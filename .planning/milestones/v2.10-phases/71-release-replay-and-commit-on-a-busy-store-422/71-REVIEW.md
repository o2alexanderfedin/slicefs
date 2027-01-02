---
phase: 71-release-replay-and-commit-on-a-busy-store-422
reviewed: 2026-12-29T16:40:17Z
depth: deep
files_reviewed: 49
files_reviewed_list:
  - crates/slicefs-traits/src/metadata.rs
  - crates/metadata/src/store_io.rs
  - crates/metadata/src/store.rs
  - crates/metadata/src/pmap.rs
  - crates/metadata/src/closure.rs
  - crates/metadata/src/xattr.rs
  - crates/metadata/src/lib.rs
  - crates/metadata/src/rehash/mod.rs
  - crates/metadata/src/wal/journal.rs
  - crates/chunk-store/src/lib.rs
  - crates/chunk-store/src/engine.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/src/stall.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/retry.rs
  - crates/slicefs/src/handlers.rs
  - crates/slicefs/src/commit_timer.rs
  - crates/slicefs/src/ctl.rs
  - crates/slicefs/src/gc.rs
  - crates/slicefs/src/lib.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/mount_target.rs
  - crates/slicefs/src/oplog.rs
  - crates/slicefs/src/request.rs
  - crates/slicefs/src/pool.rs
  - crates/slicefs/src/collector.rs
  - crates/slicefs/src/rehash.rs
  - crates/slicefs/src/roots.rs
  - crates/slicefs/src/import.rs
  - crates/slicefs/src/patient_wait_tests.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/cmd/mod.rs
  - crates/slicefs-cli/src/cmd/offline.rs
  - crates/slicefs-cli/src/cmd/mount.rs
  - crates/slicefs-cli/src/cmd/refs.rs
  - crates/slicefs-cli/src/cmd/store.rs
  - crates/slicefs-cli/tests/busy_exit_codes.rs
  - crates/slicefs-cli/tests/crash_inproc/commit_retry.rs
  - docs/user/config.md
  - docs/user/README.md
  - docs/user/commands.md
  - docs/user/install.md
  - docs/user/limits.md
  - docs/user/roots.md
  - docs/releases/whats-new.md
  - docs/design/request-handling.md
  - docs/design/write-log.md
findings:
  critical: 2
  warning: 3
  info: 6
  total: 11
  necessity: 0
status: issues_found
---

# Phase 71: Code Review Report

**Reviewed:** 2026-12-29T16:40:17Z
**Depth:** deep
**Files Reviewed:** 49
**Status:** issues_found

## Summary

Scope: the non-`.planning` files of `git diff origin/develop...HEAD` on
`gsd/phase-71-busy-store` (HEAD `00f9fb5d`). I read the product diff in full:
the metadata busy mapping (`busy_or`), the engine flush stall (`flush_turn`),
the release split and the release park, the endless park item, the commit
retry (`retry_busy_with`, `commit_retrying`, `retried_unit`), the final unit
of `shutdown`, the replay arms, the exit-code mapping, the gc 3-over-75 rule
and the wire types. I also traced the callers of these paths into files that
the phase did not change (`wal/journal.rs`, `engine.rs` `commit_branch`,
`mount_target.rs`, `import.rs`). The docs in `docs/user` and `docs/design`
were checked against the code.

Test files were sampled, not read in full. For the exit codes I searched all
crates for `EX_TEMPFAIL`, `is_busy_error` and `exit_code(`. Sampled: the D-15 sustained-writes test
and the REL-01 order test in `patient_wait_tests.rs`, the structure of
`busy_exit_codes.rs` and `crash_inproc/commit_retry.rs`, and the new tests
of `retry.rs`, `handlers.rs`, `ctl.rs`, `gc.rs` and `cmd/*.rs`. Not opened:
`busy_map_tests.rs`, `store_busy_tests.rs`, `stress_harness.rs` (skimmed
only), the two `upload_slots.rs` files, `follow_tests.rs`,
`collector_wiring_tests.rs`, `coverage_boost_tests.rs`, `reply_after_locks.rs`,
`crash_inproc/{fault,hosts,main}.rs`, `store_host.rs`.

Checked and found sound: the engine flush stall counts from its own first
turn with a `progress_at` snapshot and resets on each upload end;
`Patience::restart` and `start_heedless` take one snapshot; the final unit
does not run a made step again; `MountEnd.busy` has `#[serde(default)]` and
no wire type has `deny_unknown_fields`, so old and new records parse both
ways; the old-client parse error on `Outcome::Busy` is the documented A9
decision; the 1 ms loops marked `real time: event poll` are bounded rig
polls. I found no path that loses acknowledged bytes.

Two defects block the phase. (1) A busy wait in the head write of a commit
still becomes `MetaError::Corrupted`, so SC3 ("the typed busy error, not
`Corrupted`") does not hold on that path. (2) A parked release that waits
behind another parked release of the same inode is dropped at its own stall
limit, and its handle is never freed (REL-01, D-06, D-08).

The necessity rubric was read; no finding is a necessity finding.

## Critical Issues

### CR-01: A busy head write of a commit gives `MetaError::Corrupted`, not `Busy`

**File:** `crates/metadata/src/wal/journal.rs:224-226`, `crates/metadata/src/store.rs:1511-1512`, `crates/chunk-store/src/engine.rs:703-710`
**Issue:** `finish_commit_outcome` writes the head through
`wal.commit_head(...)`. All three journal strategies (`per_op`,
`flush_on_fsync`, `periodic`) end in `Journal::commit_head`, which calls
`cs.commit_branch(...)`. `commit_branch` runs `w.flush()` first. Since this
phase (owner answer Q3), `Writer::flush` gives `Error::Busy(slot_stall)`
after `slot_stall` with no store progress. Two maps then drop the type:

- `journal.rs:226`: `.map_err(|e| WalError::Io(io::Error::other(e.to_string())))`
  turns the chunk-store error into text.
- `store.rs:1512`: `.map_err(|e| MetaError::Corrupted(format!("commit: head write failed: {e}")))`
  has no `busy_or`.

Failure scenario: on a live mount, `root commit` passes its pre-gate sync
and the object and content syncs of the finish. The gate is released during
the finish, so FUSE writes keep putting objects into the same writer. When
the backend stops before the head write, `commit_branch`'s flush must seal
and upload these new packs. It waits `slot_stall`, gives `Busy`, and the
commit ends with `Corrupted("commit: head write failed: no pack upload of
the store ended for 60 s ...")`. `retried_unit` uses `busy_by_result`, so
`Corrupted` is `Done`: no retry, the user sees "corrupted data", and the CLI
exits 1, not 75. The commit timer logs the same false "corrupted" text. This
is the exact case that SC3 and Q1 ("also where it became `Corrupted`
before") exclude. No test covers it: the no-progress tests make the store
busy at the pre-gate sync or the object sync.
**Fix:** Keep the type through the journal and map it at the boundary:
```rust
// journal.rs
cs.commit_branch(&self.log, head, crate::kinds::K_COMMIT, note, cut.last)
    .map(drop)
    .map_err(|e| WalError::Io(io::Error::other(e)))?;   // keep chunk_store::Error inside

// store.rs (finish_commit_outcome)
wal.commit_head(cut, &cs, chunk_store::ObjectId(commit_key.0), &note)
    .map_err(|e| match e {
        WalError::Io(io) => busy_or(io, |io| MetaError::Corrupted(format!("commit: head write failed: {io}"))),
        e => MetaError::Corrupted(format!("commit: head write failed: {e}")),
    })?;
```
Add a test on the `slow_mount` rig: hold the pack writes after the content
sync (a pause hook) and put objects from another thread, then check that
`root commit` gives `MetaError::Busy` at the stall limit and retries while
the store makes progress.

### CR-02: A release parked behind a parked release is dropped at its stall limit, and its handle is never freed

**File:** `crates/slicefs/src/retry.rs:631-648`, `crates/slicefs/src/fuse_callbacks.rs:184`, `crates/slicefs/src/fuse_callbacks.rs:292-301`
**Issue:** `release_request_parked` puts a release behind the parked items of
its inode with `detached: false` (`fuse_callbacks.rs:184`), so its handle
stays in the table until the item runs. `expire_behind_endless` checks every
item behind an endless head and removes the item at `Stalled` or `Deadline`
(`retry.rs:639-642`). It does not skip an item that is itself endless. A
`ReleaseItem` has a `Patience` with no deadline but with the stall limit, so
it is removed after `stall_limit` with no progress. `ReleaseItem::give_up`
only prints a line. The handle is never detached.

Failure scenario: a file has a write handle A and a read handle B. A is
closed on a busy store: its detach runs, the finalize is busy, and the rest
is parked as an endless head (detached). Then B is closed: its release goes
behind A with `detached: false`. The store makes no progress for
`stall_limit`. B's item is removed and given up. B's handle is never
detached:

- B's handle stays in `handles` and in `open_count` until the unmount. If
  the file was unlinked, its inode and its content are not reclaimed until
  the unmount (`uncount` never runs for B).
- The log line says "the park ends (a stop or the unmount)", which is false
  here.

(With a write handle B, A's next attempt sees `write_handles > 0` and ends
`Done` within one pause, so B becomes the head before its stall limit. A
write handle that is open when A is released stops A from parking. So the
leak needs a read handle B.)

This breaks REL-01 ("a release frees its handle once"), D-06 ("the stall
limit does not end it"; "a release always frees its handle", #408) and D-08
("on a live mount the item does not end at the stall"). Decision (b) of
71-06 gave a wait end to the requests behind a parked release because they
have a caller that waits. A parked release has no such caller, and the
summary of 71-06 does not name this case. The order test
`rel01_two_releases_of_one_inode_finish_in_order` frees the store at once,
so it does not see it. The loom model of an item behind an endless head
uses a non-endless item.
**Fix:** An endless item behind an endless head has no caller that waits,
so it must not expire. Skip it in the scan:
```rust
while i < q.len() {
    if q[i].endless {
        i += 1;
        continue;
    }
    let v = q[i].check();
    ...
}
```
(The same filter belongs in `next_due` for the `behind` times.) Add a test:
the release of a write handle and then of a read handle of one inode, no
store progress for more than `stall_limit`,
then the store is free. Both handles must be gone, `open_count` must be 0,
and the cell must be retired.

## Warnings

### WR-01: The zero hand-back of the `root commit` cut has no test with full upload slots at each cut

**File:** `crates/slicefs/src/ctl.rs:677-683`, `crates/slicefs/src/commit_timer.rs:107-115`, `crates/slicefs/src/commit_timer.rs:218`
**Issue:** The cut of `root commit` runs with a hand-back of zero
(`ctl.rs:683`). Each try first runs the pre-gate `content().sync()`, which
waits until the packs are durable. A cut ends busy only if writers fill the
open pack and both upload slots again between that sync and the exclusive
gate. When that happens at every try while uploads keep ending (progress),
`retry_busy_with` does not give up, and it tries again. The retry holds the
head lock across its pauses (D-03), so the commit timer (`timed_commit`
takes `hold_head`) cannot commit while it runs. In that case the mount makes
no commit and the journal grows until the writes slow down. D-15 names this
risk ("with steady writes the slots can be full at every cut while the
store makes progress, so the retry never ends"). The evidence for zero does
not cover it:
`commit_retry_ends_with_success_while_writers_keep_the_slots_busy`
(`patient_wait_tests.rs:5311`) frees the disk for `UPLOAD_FREE` (2 s) in
every 5 s interval, and 71-08-SUMMARY says: "Saturated real writes are not
measured: in the rig only the first try is forced busy."
**Fix:** Bound the risk in code, or prove that it does not occur. For
example, raise the hand-back of the cut after each busy cut try (0, then
`PAUSE_MIN`, doubled up to `SLOT_YIELD`), so a later try waits a short time
under the gate and gets a slot. Add a test variant with no free window
(uploads end one at a time and the writers refill at once) that shows that
`root commit` ends.

### WR-02: Some command paths still turn a busy store error into text, so they exit 1, not 75

**File:** `crates/slicefs/src/import.rs:179`, `crates/slicefs/src/mount_target.rs:126`
**Issue:** Owner answer Q2 says that each command that ends with a busy
store exits 75, and `BUSY_EXIT_HELP` on `import` says so. But:

- `import.rs:179`: `sink.finish().map_err(|e| format!("import: the tar view: {e}"))?`.
  `TarView::finish` puts the last chunks and the manifest of the tar view
  (`tar/view.rs:68`), so a seed-like import with `--tar-view` on a busy
  store gets a slot-wait `Busy`. The `format!` drops the type, and
  `slicefs import` exits 1.
- `mount_target.rs:126`: `closed.map_err(|e| format!("closing the chunk store failed: {e}"))?`
  in `recover_pending_log` (`root keep`, `root commit` on an unmounted
  store, `rehash` of a source with a log). `close` now gives `Busy` after
  `slot_stall` (Q3). This is less likely after a good commit, because the
  commit synced, but the type is still lost.

`every_fail_site_passes_exit_code` reads only the text of the `fail(` calls,
so it cannot see a type that was lost earlier in the chain.
**Fix:** Keep the source, as `rehash.rs` `step_failed` and `roots.rs`
`Caused` do:
```rust
let (root, counts) = sink.finish().map_err(|e| step_error(format!("import: the tar view: {e}"), e))?;
```
In `recover_pending_log`, return the chunk-store error with the text as a
wrapper whose `source()` is that error. Add one end-to-end exit-code test
for `import --tar-view` on a held disk.

### WR-03: The exit-code tests do not test what they say for most commands

**File:** `crates/slicefs-cli/src/cmd/offline.rs:134-149`, `crates/slicefs-cli/src/cmd/offline.rs:152-162`, `crates/slicefs-cli/tests/busy_exit_codes.rs:290`
**Issue:** Q2 asks for a test of the code of each command that can give
75. Only `root commit` (`busy_exit_codes.rs:290`) and `gc`
(`collector_wiring_tests.rs:352`) run the command on a busy store. The
other cases build the error by hand:

- `exit_code_of_a_busy_seed_close_is_75` makes a `test_busy_error`, puts it
  through `?`, and checks `exit_code`. It never runs `seed`, so it passes
  whatever `seed` does with the error.
- `gc_exit_code_index_step_wins_over_busy` says "3 wins over 75", but its
  own comment says that no error is both. The test only checks two separate
  errors, so it cannot fail when the order of the checks changes. (The real
  precedence test is `gc.rs` `a_busy_round_after_a_failed_index_step_ends_with_the_index_error`.)

`root keep` (`roots.rs` `a_keep_whose_replay_gave_up_on_a_busy_store_keeps_the_busy_source`)
and `rehash` (`rehash.rs` `a_busy_rehash_sync_keeps_the_busy_type`,
`a_busy_rehash_copy_keeps_the_busy_type`) at least run their real error
wrappers, with a hand-made busy error. `seed`, `import` and `store create`
have no test that sees a busy error go through the command to the exit
code. WR-02 shows that `import` loses it on one path.
**Fix:** Use the held-disk rig of `busy_exit_codes.rs` for `seed` and
`import` (the commands that put the most), and drop or rename the two
synthetic tests so their names do not claim a command-level check.

## Info

### IN-01: The give-up text of a replay prints the stall limit in `Debug` form

**File:** `crates/slicefs/src/oplog.rs:659`
**Issue:** `format!("the store made no progress for {:?}", fs.stall_limit())`
prints `60s`. Every other busy text prints `60 s` (`busy_text`,
`limit_words`, `busy_error`). The mount start error then has two forms of
the same limit.
**Fix:** Use the one limit formatter (see IN-03).

### IN-02: The doc comment of `node_err` is now the first paragraph of `busy_or`

**File:** `crates/metadata/src/store_io.rs:117-143`
**Issue:** `busy_or` was put between the doc comment of `node_err` and
`node_err`. Rustdoc now shows "The metadata error for a node `what` that
could not be read ..." as the start of the `busy_or` doc, and `node_err`
(public) has no doc.
**Fix:** Move lines 117-119 down to just above `pub fn node_err`.

### IN-03: Four copies of the same limit formatter

**File:** `crates/slicefs-traits/src/metadata.rs:108` (`limit_text`), `crates/slicefs/src/filesystem.rs:7071` (`limit_words`), `crates/chunk-store/src/lib.rs:80-81` (`busy_error`), `crates/slicefs/src/oplog.rs:659`
**Issue:** The same "whole seconds, else milliseconds" rule is written
three times, and IN-01 is a fourth form. A later change to one copy makes
the texts differ.
**Fix:** Keep one public helper (for example in `slicefs-traits`) and call
it from the other sites.

### IN-04: The stall kind of a busy error is guessed from two equal durations

**File:** `crates/chunk-store/src/lib.rs:73`
**Issue:** `busy_error(limit, HandBack::current() != Some(limit))` treats
an exit as a hand-back exit when its limit equals the hand-back of the
thread. A stall exit whose stall limit equals the hand-back (for example
`mount.stall_limit = 10` and `SLOT_YIELD = 10 s`) is then a hand-back exit:
`store_busy_limit` is `None`, and `MetaError::Busy` loses its `stall`. The
text was already chosen this way in Phase 70; this phase also makes the
`stall` field depend on it.
**Fix:** Let the engine say which bound ended the wait
(`Error::Busy { limit, handed_back: bool }`, or a second variant) and map
that.

### IN-05: `release_step` finalizes the inode of the request, not the inode of the handle

**File:** `crates/slicefs/src/fuse_callbacks.rs:230-244`
**Issue:** The old code finalized `h.ino` (the inode that the handle
table holds). `release_step` calls `fs.finalize_released(ino, ...)` with the
`ino` of the FUSE request and drops `Detached.ino`. They are the same today.
If a backend sends another inode number for a release, the finalize runs
on the wrong cell and the dirty cell of the handle stays.
**Fix:** Keep `Detached.ino` from `release_detach` (in `ReleaseItem` when the
item detached) and pass that inode to `finalize_released`.

### IN-06: `config.md` says that a commit does not hand back

**File:** `docs/user/config.md:108`
**Issue:** "The other callers do not stop after 10 s: the flusher, a
commit, ..." is not true for the cut of `root commit`, which hands back at
once (D-15, `ctl.rs:683`). `request-handling.md` says it correctly.
**Fix:** Write "a commit of the timer, the final commit" there, and add one
sentence that the cut of `root commit` stops its slot wait at once and
tries again outside the gate.

---

_Reviewed: 2026-12-29_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
