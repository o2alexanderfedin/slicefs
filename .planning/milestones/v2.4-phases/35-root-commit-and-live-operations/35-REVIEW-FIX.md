---
phase: 35-root-commit-and-live-operations
fixed_at: 2026-12-01T22:52:56Z
review_path: .planning/phases/35-root-commit-and-live-operations/35-REVIEW.md
iteration: 1
findings_in_scope: 10
fixed: 9
skipped: 1
status: partial
---

# Phase 35: Code Review Fix Report

**Fixed at:** 2026-12-01T22:52:56Z
**Source review:** .planning/phases/35-root-commit-and-live-operations/35-REVIEW.md
**Iteration:** 1
**Branch:** `fix/phase-35-review` (from `origin/develop` at `c7a0336`)

**Summary:**

- Findings in scope: 10 (WR-01 to WR-04, IN-01 to IN-06)
- Fixed: 9 (IN-02 as a doc change only)
- Skipped: 1 (IN-06)

Each code fix (WR-01 to WR-04, IN-01, IN-04, IN-05) has a test that failed
before the fix and passes after it. IN-02 and IN-03 are doc changes with no
test. Three tests were added as guards after their fix and did not fail
first: `head_requests_return_during_a_gc_parked_in_the_mark` (WR-02),
`a_folder_at_the_reply_path_fails_the_reply` (WR-03), and the two GC-start
tests of WR-02, which failed with `GcRunning` when the head take of
`gc_start_with` was removed for the check. Each commit passed `cargo test
--workspace` and `scripts/safety/clippy.sh` before it was made.

IN-02, IN-03 and IN-04 share one commit (41d2b05): all three are changes of
docs and help texts.

## Where the gates ran

- `cargo test --workspace` and `scripts/safety/clippy.sh` (toolchain 1.100.0,
  with `unsafe-count.sh`): in this worktree on macOS (Darwin), before each
  commit. All green.
- `scripts/docker-linux-test/run.sh test` and `run.sh roots-smoke`: in Docker
  (OrbStack, Linux FUSE), with `SLICEFS_TARGET_VOL=slicefs-target-fix35`,
  first on the tree of 41d2b05, then again on the tree of the last code
  commit a3c347d (the WR-02 GC-start tests). All green. On 41d2b05 the first `test`
  run failed once in `chunk-store`
  `index_tests::a_spilled_idx_is_the_same_as_one_from_ram` with a 10 s store
  wait timeout, while the local gates ran at the same time on the host. The
  run again, with no other load, passed. That test does not touch the code
  of this branch.
- The coverage run (`run.sh coverage`, floor 95.00) was not run, so the
  number is not measured. Each new branch has a test, except two probe
  branches of `ctl::probe` (a `flock` error that is not `WouldBlock`), which
  no portable test can make.

## Fixed Issues

### WR-01: The request thread claims and runs queued requests after `stop_ctl`

**Status:** fixed: requires human verification (a thread stop condition)
**Files modified:** `crates/slicefs-cli/src/ctl.rs`, `crates/slicefs-cli/tests/ctl_spool_tests.rs`
**Commit:** d97f4b2
**Applied fix:** the claim check of `serve_once` in `start_server` is now
`fs.is_shut_down() || signal.is_stopped()`. Test
`a_stop_with_no_shutdown_claims_no_more_requests`: two requests come in one
look; request 1 (`root commit`) waits for the gate that the test holds;
`stop_ctl` starts; the gate goes free; request 2 stays `.req`.

### WR-02: A commit between read and publish breaks `--snapshot`, `clone` and `pin add --ref`

**Status:** fixed: requires human verification (a new lock in the lock order)
**Files modified:** `crates/chunk-store/src/sync.rs`, `crates/slicefs-cli/src/filesystem.rs`, `crates/slicefs-cli/src/commit_timer.rs`, `crates/slicefs-cli/src/ctl.rs`, `crates/slicefs-cli/tests/ctl_spool_tests.rs`, `docs/user/roots.md`
**Commit:** 893dc5d
**Applied fix:** option (a) of the review, a head lock.

- `SliceFsFilesystem::hold_head` is a ranked mutex with the new rank
  `Rank::Head = 0`, before the gate. It is the first lock of a thread; a
  second take panics in a debug build.
- Each commit that moves the head of a mount holds it to its end:
  `timed_commit` and `commit_unless_shut_down` take it; `commit_now` needs
  the held guard as an argument.
- `gc_start_with` takes it before `wait_for_commit` and the gate, and
  releases it right after the gate. It is never held for the mark or the
  sweep.
- The request thread holds it for the whole `root commit` request, for
  `root clone`, and for `pin add --ref`. `root create` and a pin of a raw
  hash do not take it (they can be long).
- The final commit of `shutdown` does not take it: `stop_ctl` joins the
  request thread first.

Deadlock check: the order is head lock, gate, `commit_lock`. No FUSE
callback, flusher step or destroy step takes the head lock. A thread that
waits for the head lock holds no other lock. The timer at shutdown gets the
gate, sees the shutdown and releases the head lock, so `stop_ctl` cannot
wait forever.

Tests: `snapshot_tags_its_commit_with_a_timer_commit_in_the_gap`,
`clone_of_the_mounted_ref_with_a_timer_commit_in_the_gap` and
`pin_of_the_mounted_ref_with_a_timer_commit_in_the_gap`. A test hook
(`test_set_request_hook`) between the read and the write starts a timer
commit; the ref must go in with no verify (`test_set_ref_verify_hook` count
0). All three failed before the fix with one verify each.
`head_requests_return_during_a_gc_parked_in_the_mark` shows that the three
requests return while a GC is parked in its mark. Three rank tests in
`chunk-store` cover `Head`.

GC start: `snapshot_tags_its_commit_with_a_gc_start_in_the_gap` and
`clone_of_the_mounted_ref_with_a_gc_start_in_the_gap` (commit a3c347d) run a full online GC
in the gap. With the head take removed from `gc_start_with`, both failed
with `GcRunning`; with it, the GC starts after the request and runs to its
end.

Not done: the commit hash in the error when the tag fails after a new
commit (the review's "at a minimum" item). With the lock, a moved head no
longer refuses the tag. But the tag can still be refused after a synced
commit, for example by the ref limits (`TooManyRefs`,
`CheckpointTooLarge`) or a failed write log. The user then gets the error
and no commit hash, as before.

### WR-03: The server does not check the owner of `ctl/` and follows symlinks

**Files modified:** `crates/slicefs-cli/src/ctl.rs`, `docs/design/unsafe-review.md`, `docs/design/store-format.md`, `docs/design/write-log.md`, `docs/user/roots.md`
**Commit:** ed3e5fd
**Applied fix:**

- A `ctl/` whose owner is not the effective user of the mount refuses the
  mount: `<store>/ctl belongs to another user (uid <n>); remove it, then
  mount again`. The check comes before the `chmod`.
- The cleanup also removes a `server.lock` that is not a regular file.
- `server.lock` opens with `O_NOFOLLOW`; its error names the path. The open
  of a claimed request also uses `O_NOFOLLOW`.
- `write_reply` removes a stale `<id>.res.tmp`, then makes the file with
  `create_new` (mode 0600).
- `geteuid` is a new `unsafe` call. It has an entry and a count line in
  `docs/design/unsafe-review.md`.

Tests: `a_ctl_folder_of_another_user_is_refused` (the pure check, because a
folder of another user needs root), `a_symlink_server_lock_is_removed_and_not_followed`,
`a_folder_server_lock_is_removed`, `the_reply_does_not_follow_a_symlink` and
`a_folder_at_the_reply_path_fails_the_reply`.

### WR-04: `server_live` treats "cannot probe" as "no server"

**Files modified:** `crates/slicefs-cli/src/ctl.rs`, `crates/slicefs-cli/src/roots.rs`, `crates/slicefs-cli/tests/ctl_spool_tests.rs`, `docs/user/roots.md`
**Commit:** 8caa05a
**Applied fix:** `ctl::probe` gives `Live`, `Absent` (no file, a free lock,
or no `flock`, which keeps F4) or `Unknown(io::Error)`. `mode` maps
`Unknown` to `<store> is in use, and <store>/ctl/server.lock cannot be read
(<cause>), so the command cannot ask a mount; run it as the user of the
mount, or retry when the store is free`. The text does not claim that a
mount runs, because `Unknown` does not prove one. `root list` and `pin list`
read the store and print `note: <store>/ctl/server.lock cannot be read
(<cause>); the list shows the last committed state of the store`. Test
`an_unreadable_server_lock_is_named` uses a `ctl` file (`Not a directory`),
which works also as root in Docker.

### IN-01: A failed reply write makes the client say "the mount ended"

**Files modified:** `crates/slicefs-cli/src/ctl.rs`, `crates/slicefs-cli/src/roots.rs`, `crates/slicefs-cli/tests/ctl_spool_tests.rs`, `docs/user/roots.md`
**Commit:** 3ac5568
**Applied fix:** the client message for "none of the files" is now `the
files of request <store>/ctl/<id>.req are gone with no answer: a new mount
start removed them, or the mount could not write its reply; the request may
or may not have run; root list shows the refs now`. The list note says
"gave no answer". No fallback `.res` is written: the cause of a failed
write (for example a full disk) also fails a second write, so the text is
the fix. Test: `send_stops_when_its_request_is_gone`.

### IN-02: Replies and requests of clients that went away stay in `ctl/`

**Status:** fixed as a doc change only
**Files modified:** `docs/user/roots.md`
**Commit:** 41d2b05
**Applied fix:** the docs say that the reply of a command stopped with
Ctrl-C, and a `.req.tmp` of a command that stopped before its rename, stay
until the next mount start. The code form (an age bound at each poll) adds
new behavior, and no user is affected now.

### IN-03: "How long a request waits" understates two requests

**Files modified:** `docs/user/roots.md`
**Commit:** 41d2b05
**Applied fix:** the section lists `root delete --force` of the default
branch (two synced records) and `root create` (a commit of an empty tree
that syncs the chunk store, made one more time when a GC begins). Checked
against `act_delete` and `act_create`.

### IN-04: The `root commit` help says "writes nothing", but the expiry pass can write

**Files modified:** `crates/slicefs-cli/src/cli.rs`, `crates/slicefs-cli/tests/root_commit_tests.rs`, `docs/user/roots.md`
**Commit:** 41d2b05
**Applied fix:** the help says "...and writes nothing, except the removals
of the expiry pass when a ref has ended". The online text in the docs says
the same. Test `commit_help_names_the_writes_of_the_expiry_pass` reads
`root commit --help`.

### IN-05: A dead request thread stays dead; `root list` fails instead of falling back

**Status:** fixed
**Files modified:** `crates/slicefs-cli/src/ctl.rs`, `crates/slicefs-cli/src/roots.rs`, `crates/slicefs-cli/tests/ctl_spool_tests.rs`, `docs/user/roots.md`
**Commit:** 6da7157
**Applied fix:** `serve_once` wraps the handler in `catch_unwind` and
replies `the mount failed while it ran request <id>: <cause>; the request
may or may not have run; root list shows the refs now`. The thread goes on.
This is safe enough: the shim locks (the head lock too) have no poison and
their guards drop on the unwind, and each registry change is one record
written before it is applied in RAM. The `StoreIo` std mutex can stay
poisoned; each later request that needs it fails with an error or a caught
panic, and the reply says so. `send` now returns a typed `Gone` error, and
`list_registry` falls back to the segments on it, with a note. Tests:
`a_panic_in_a_handler_gets_an_error_reply`,
`list_reads_the_store_when_the_mount_ends_first`; the old "server is gone"
test now uses `root set`.

## Skipped Issues

### IN-06: A `root list` reply holds several copies of the registry at once

**File:** `crates/slicefs-cli/src/ctl.rs:239`
**Reason:** skipped: not trivial. The code fix changes the reply format (a
second raw file or base64), and the peak is bounded (about 160 MiB only for
a registry near the 32 MiB checkpoint limit). No store is near that limit,
and no user is affected now. A doc sentence would need a measured number,
which this run did not take.
**Original issue:** `Op::List` holds the registry clone, the checkpoint,
its hex text and the JSON at the same time.

## Notes

- No nested `rf-35-*` worktree was made: this agent already ran in its own
  worktree on the branch that the task names.
- `35-REVIEW.md` was missing on `origin/develop`. It was copied from the
  main checkout and committed first (a6b6a29).
- `catch_unwind` (IN-05) works in the shipped binary: no profile sets
  `panic = "abort"`.
- WR-03 compares the owner of `ctl/` with `geteuid()`. On a file system that
  maps owners (for example NFS with root squash), a second mount can be
  refused. Remove `ctl/` then, as the message says.
- The WR-01 test gives the stop 300 ms to set its signal before the gate
  goes free. Under very heavy load it can fail falsely.
- The Docker volume `slicefs-target-fix35` was removed after the runs.

---

_Fixed: 2026-12-01T22:52:56Z_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
