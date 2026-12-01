---
phase: 35-root-commit-and-live-operations
reviewed: 2026-12-01T21:06:26Z
depth: deep
files_reviewed: 25
files_reviewed_list:
  - crates/slicefs-cli/src/ctl.rs
  - crates/slicefs-cli/src/roots.rs
  - crates/slicefs-cli/src/pins.rs
  - crates/slicefs-cli/src/expiry.rs
  - crates/slicefs-cli/src/mount.rs
  - crates/slicefs-cli/src/mount_target.rs
  - crates/slicefs-cli/src/filesystem.rs
  - crates/slicefs-cli/src/commit_timer.rs
  - crates/slicefs-cli/src/header.rs
  - crates/slicefs-cli/src/cli.rs
  - crates/slicefs-cli/src/gc.rs
  - crates/slicefs-cli/src/lib.rs
  - crates/metadata/src/store.rs
  - crates/metadata/src/store_io.rs
  - crates/metadata/tests/commit_tests.rs
  - crates/metadata/tests/ref_race_tests.rs
  - crates/slicefs-cli/tests/ctl_spool_tests.rs
  - crates/slicefs-cli/tests/root_commit_tests.rs
  - crates/slicefs-cli/tests/root_commands_tests.rs
  - crates/slicefs-cli/tests/temp_branch_tests.rs
  - scripts/docker-linux-test/roots-smoke.sh
  - scripts/docker-linux-test/run.sh
  - docs/user/roots.md
  - docs/user/limits.md
  - docs/design/store-format.md
findings:
  critical: 0
  warning: 4
  info: 6
  total: 10
  necessity: 0
status: issues_found
---

# Phase 35: Code Review Report

**Reviewed:** 2026-12-01T21:06:26Z
**Depth:** deep
**Files Reviewed:** 25
**Status:** issues_found

## Summary

Scope: the union of files changed by the `feat(35-*)`, `fix(35-*)` and `test(35-*)` commits on
`feat/phase-35-root-commit-live` (HEAD `1ea1e1d`), without `.planning/`. The docs in
`docs/design/write-log.md` and `docs/design/limits.md` were read only for the claims below.

What I checked and found sound:

- **Spool file states.** `.req -> .running -> .res.tmp -> .res`. Each step makes the next file
  before the last one goes, so the client check of `.req`, then `.running`, then `.res` in
  `send` (ctl.rs:594) cannot miss a live request.
- **Stale-file cleanup.** The cleanup runs before the server lock is taken (ctl.rs:173-189).
- **IN-01 window of Phase 34.** It is closed: `prepare` runs after the root lock (mount.rs:905).
- **Join order at a clean unmount.** The order is `shut_down` flag, flusher join, ctl join, gate,
  final commit (filesystem.rs:3880-3889). `commit_now` checks the shutdown before and after the
  gate. So no request commits after the final commit, and the join holds no ranked lock.
- **Online vs offline choice.** It reads only lock results (ctl.rs:530-542).
- **`put_ref_fresh` (store.rs:1695-1720).** It is safe in the cases that its doc lists:
  - A dedup hit goes into the touched set of the running GC (chunk-store lib.rs:1902-1949).
  - The scratch store has a new `StoreIo` and node cache, so every node is put again.
  - A change of the `begun` counter refuses the publish.
- **Durability.** A registry change goes through `log_durable`, and the root commit goes through
  `install_root`. All mount strategies implement `cut`, so the root record is synced before the
  reply.
- **`Flock`.** It wraps every `flock` holder in the CLI: the store lock, `RootLock` and
  `server.lock`.

Problems found:

- **No Critical issues.**
- **WR-01: the stop of the request thread.** The thread does not stop claiming requests on the
  stop signal. The `stop_ctl` contract ("claims no request after the stop; waits for at most one
  request") is false when `Started::stop` runs with no shutdown.
- **WR-02: a race with the commit timer and the GC-start commit.** These requests read a target
  of the mounted ref, then publish it later: the `--snapshot` tag, `root clone` of the mounted
  ref, and `pin add --ref <mounted>`. A commit in between takes away the "named" fast path. The
  request then fails with `GcRunning` (for `--snapshot`, after its commit was already written) or
  walks the whole closure.
- **WR-03: the `ctl/` folder.** Its owner is not checked, and the server follows symlinks for
  `server.lock` and `<id>.res.tmp`.
- **WR-04: `server_live`.** It treats "cannot open or probe" as "no server". A user who cannot
  read `ctl/` gets a "retry when it ends" message, and a retry never helps.

The Info items are about misleading client messages, files that stay in the spool, the
precision of the docs and help texts, and the peak memory of `root list` replies.

No necessity findings. The server-side re-checks (`check_commit_args` and the canonical-name check
in `request_id`) guard a trust boundary.

## Warnings

### WR-01: The request thread claims and runs queued requests after `stop_ctl` when no shutdown came first

**File:** `crates/slicefs-cli/src/ctl.rs:216-226`, `crates/slicefs-cli/src/ctl.rs:453-471`. The contract is at `crates/slicefs-cli/src/filesystem.rs:3843-3845`, and the caller is `crates/slicefs-cli/src/mount.rs:1046-1050`.

**Issue:** `serve_once` checks only the `is_shut_down` closure before each claim (ctl.rs:469). It
never checks the stop signal of the thread, which `start_server` gives as `|| fs.is_shut_down()`
(ctl.rs:226). The outer loop sees `signal` again only after `serve_once` has handled every
`.req` that it listed. `Started::stop` with no `shutdown()` before it is the path that the code
calls "a crash" (mount.rs:1046-1049). On that path `is_shut_down()` stays false, so after
`stop.stop()` the thread still does these things:

- It claims and runs every queued request: `root commit` (a real commit through `commit_now`,
  because the shutdown check passes), deletes, pins and so on.
- `stop_ctl` waits for the whole queue, not for "at most the one request in flight".

This breaks the documented contract at filesystem.rs:3843-3845 and the claim in
docs/user/roots.md ("At an unmount, the mount stops the request thread ... The stop waits for
the request that runs at that time"). It also means that writes land in the mount after
`Started::stop` began. The stop has already decided that the mount did not end cleanly.

**Fix:** Stop the claims on the stop signal too:

```rust
let stopping = || fs.is_shut_down() || signal.is_stopped();
serve_once(&dir, stopping, |op| handle(&fs, &store, node_id, op));
```

Add a test: queue two `.req` files, call `stop_ctl()` with no `shutdown()`, and assert that at
most one of them was claimed.

### WR-02: A commit between read and publish breaks `--snapshot`, `clone` and `pin add --ref` of the mounted ref

**File:** `crates/slicefs-cli/src/ctl.rs:426-437` (commit, then `snapshot_tag`),
`crates/slicefs-cli/src/ctl.rs:335-358` (`change`: decide, expiry pass, then act),
`crates/slicefs-cli/src/roots.rs:794-808` (`decide_clone` / `act_clone`),
`crates/slicefs-cli/src/roots.rs:839-843` (`snapshot_tag`),
`crates/slicefs-cli/src/pins.rs:62,88`, and `crates/metadata/src/store.rs:1633-1653,1725-1727`.

**Issue:** `put_ref` publishes at once only when the target is `named`: it must be the head or
the target of a ref (store.rs:1727). Three online requests read a target of the mounted ref,
release every lock, and then call `put_ref`:

- `root commit --snapshot`, after `commit_now` returns (ctl.rs:430-437), or after it reads
  `target()` in the no-change path.
- `root clone <mounted>`. `decide_clone` reads `src.target`, then the expiry pass runs, then
  `act_clone` publishes.
- `pin add --ref <mounted>`.

The commit timer (commit_timer.rs:125) and the commit at the start of an online GC can run in
that window. Each one moves the head and the owner's registry target. The old commit then has
these properties:

- No ref names it. It is only the first parent of the head, and parents are weak links for the GC.
- If a GC runs, `put_ref` returns `GcRunning`: "a GC is running and target ... is not the head
  and no ref names it". For `--snapshot`, the commit was already written and synced. The client
  gets only an error, with no commit hash, and the user cannot know that the commit exists.
- If no GC runs, `put_ref` runs `verify_closure` over the whole state of the commit
  (store.rs:1654). On a large tree this is a long walk on the single request thread. All other
  requests and the unmount join (WR-01) wait for it.

The docs promise the opposite for the tag of `--snapshot`: it "waits for at most one commit that
runs at that time, and one sync of the write log" (docs/user/roots.md, "On a mounted store" of
`root commit`, and "How long a request waits").

Data is safe: protocol C refuses rather than publish an unverified target. But the behavior and
the docs differ, and the error comes after a durable commit.

**Fix:** Do not let another commit run between the read and the publish. Pick one of these:

- (a) Add a commit-serialization mutex. `commit_timer::commit`, the GC-start commit and the ctl
  thread all take it. The ctl thread holds it across `commit_now` and `snapshot_tag`, and across
  decide and act for `Clone` and for `PinAdd { from_ref }`.
- (b) For clone and `--ref`, resolve the source ID in `decide`, and read its current target under
  `commit_lock` in a `put_ref_from(source_id, …)` variant, as `update_ref` does. D18 ("last
  committed state") allows that. For `--snapshot`, put the tag entry into the same `RootUpdate`
  as the commit: pass it through `begin_commit_with` and apply it to `registry` in
  `finish_inner`.

At a minimum, when `snapshot_tag` fails after a new commit, return the commit hash in the error
text.

### WR-03: The server does not check the owner of `ctl/`, and it follows symlinks for `server.lock` and `<id>.res.tmp`

**File:** `crates/slicefs-cli/src/ctl.rs:167-172`, `crates/slicefs-cli/src/ctl.rs:175-177`,
`crates/slicefs-cli/src/ctl.rs:189`, and `crates/slicefs-cli/src/ctl.rs:484-488`.

**Issue:** The spool's access control depends on "`ctl/` is mode 0700". `prepare` only calls
`set_permissions(0o700)` on a `ctl` folder that already exists. It never checks that the folder
belongs to the user of the mount. A daemon that runs as root (common on Linux with `allow_other`)
can chmod a folder of another user, and that user still owns the folder. Here is the scenario:

1. A user who can write the store folder makes `ctl/` before the first mount.
2. That user keeps full access to the spool, so they can send `root delete --force` and other
   requests.
3. That user can plant symlinks:
   - The cleanup skips `server.lock` by name and never checks its type (ctl.rs:175). `prepare`
     then opens `server.lock` with `create(true)`, and the open follows a symlink (ctl.rs:189). A
     root daemon then makes an empty file at any path that the link names, for example
     `/etc/nologin`.
   - `std::fs::write(&tmp, body)` on `<id>.res.tmp` (ctl.rs:487) follows a symlink and truncates
     its target. So the root daemon overwrites any file with the JSON of the reply.

A `server.lock` that is a folder makes the mount fail with a bare `Is a directory` error that
does not name the path.

The precondition is write access to the store folder, which is already a strong position. But
this phase adds the claim that the spool is private (docs/user/roots.md: "mode 0700"), and the
code does not enforce it.

**Fix:**

- After the create or chmod, refuse a `ctl` folder whose `metadata().uid()` is not
  `geteuid()`: "`<store>/ctl` belongs to another user; remove it, then mount again".
- In the cleanup, also remove `server.lock` when it is not a regular file.
- Open `server.lock` with `custom_flags(libc::O_NOFOLLOW)`.
- Write the reply through `OpenOptions::new().write(true).create_new(true)` (O_EXCL does not
  follow a symlink), after a `remove_file` of a stale `.res.tmp`.
- Name the path in the error of the `server.lock` open.

### WR-04: `server_live` treats "cannot probe" as "no server", so the choice of mode gives a wrong and permanent "in use, retry" message

**File:** `crates/slicefs-cli/src/ctl.rs:544-549`, `crates/slicefs-cli/src/ctl.rs:533-541`, and
`crates/slicefs-cli/src/roots.rs:143-152`.

**Issue:** `server_live` returns `false` when `File::open(ctl/server.lock)` fails for any reason,
and when the lock probe returns an error that is not `WouldBlock`. Take a mount that a different
user runs (for example root), with `ctl/` at 0700. Another user who runs any changing root or pin
command gets these results:

1. `try_lock_offline` returns `None`, because the mount holds the store lock.
2. `server_live` returns false, because the open of `server.lock` fails with `EACCES`.
3. The error is "`<store>` is in use: another command (gc, seed, rehash, root or pin) runs now,
   or a mount starts or stops now; retry when it ends".

The message is wrong (the store is mounted, and no other command runs), and a retry never
succeeds. `root list` and `pin list` silently fall back to the committed segments. This is the
pre-phase-35 behavior, but it is not what the docs describe for a live mount ("When the request
server of a mount holds `ctl/server.lock`, they ask the mount").

**Fix:** Return a three-state result from the probe: `Live`, `Absent` (`NotFound`, or the lock
is free) and `Unknown(io::Error)`. In `mode`, map `Unknown` to an error that names the cause, for
example "`<store>` is mounted, but `<store>/ctl/server.lock` cannot be read: Permission denied;
run the command as the user of the mount". In `list_registry`, keep the fallback for `Unknown`,
but print a note on stderr that the list shows the last committed state.

## Info

### IN-01: A failed reply write makes the client say "the mount ended", although the mount is alive and the request may have run

**File:** `crates/slicefs-cli/src/ctl.rs:484-492` and `crates/slicefs-cli/src/ctl.rs:594-596`.

**Issue:** The server's reply write can fail, for example on a full disk. The server then logs to
its own stderr and removes `.running`, and no `.res` exists. The client sees none of the three
files and prints "the mount of `<store>` ended before it answered", but the mount still runs. A
`root commit` or a `root delete` in that state has run. A stale `.res.tmp` can also stay.

**Fix:** When the reply write fails, keep `.running`. Or write a short fallback `.res` with
`Outcome::Error("the mount could not write its reply: …")`. Make the client's "none of the files"
text say "the request files are gone (a new mount start, or a failed reply)".

### IN-02: Replies and requests of clients that went away stay in `ctl/` until the next mount start

**File:** `crates/slicefs-cli/src/ctl.rs:453-494` and `crates/slicefs-cli/src/ctl.rs:558-599`.

**Issue:** These files stay for the whole life of the mount:

- After Ctrl-C (which the docs describe), the server still runs the request and writes
  `<id>.res`. No process reads or removes that file.
- A `.req` that stays unclaimed at shutdown stays too.
- A `<id>.req.tmp` of a client that failed between create and rename stays too.

Only the next mount start removes them. On a mount that runs for a long time and is driven by
scripts that time out, the folder grows without a limit. The docs say that the request "stays";
they do not say that its reply stays too.

**Fix:** At each poll, remove `.res` and `.req.tmp` files whose mtime is older than a bound (for
example 1 h). Or document that a reply stays until the next mount start.

### IN-03: "How long a request waits" understates two requests

**File:** `docs/user/roots.md` ("How long a request waits"), `crates/slicefs-cli/src/roots.rs:932-949`
and `crates/slicefs-cli/src/roots.rs:569-594`.

**Issue:** The docs say that each ref change "waits for at most one commit and one sync of its
record". Two requests do more:

- `root delete --force` of the default branch writes two synced records: `update_ref`, then
  `del_ref`. Each one takes `commit_lock`.
- `root create` makes a full scratch commit before its record. That commit includes `cs.sync()`
  of the mount's chunk store, so it waits for all unsynced pack data of the mount. After a GC
  begins, it makes the commit up to two times.

**Fix:** List both exceptions in the docs.

### IN-04: The `root commit` help says "writes nothing" for no change, but the expiry pass can write

**File:** `crates/slicefs-cli/src/cli.rs:459-464`.

**Issue:** The help says "With no change and no --snapshot, it prints the hash that the ref has
and writes nothing." Offline (roots.rs:1320-1334) and online (ctl.rs:421-425), the expiry pass
runs and writes synced `RefDel` records when a ref has ended. docs/user/roots.md describes this
correctly. The help text does not.

**Fix:** Change the text to "...and writes nothing (except the removals of the expiry pass when a
ref has ended)".

### IN-05: A request thread that died stays dead for the life of the mount, and `root list` fails instead of falling back

**File:** `crates/slicefs-cli/src/ctl.rs:216-230` and `crates/slicefs-cli/src/roots.rs:143-150`.

**Issue:** No `catch_unwind` protects `handle`. A panic in a handler unwinds the `slicefs-ctl`
thread. Two code paths could panic: a poisoned `StoreIo` mutex in `act_create` (roots.rs:571),
or a rank `debug_assert` in a debug build. After the panic, the server lock is free, but the mount
still holds the store lock. Every later changing command then gets "in use ... retry when it ends"
until the unmount. `stop_ctl` reports the panic only at the unmount. Separately, `list_registry`
calls `ctl::registry` when `server_live` is true. If the server ends before it answers, `root
list` fails with the "ended before it answered" error. It does not read the segments, which it
can always do.

**Fix:** Wrap `handle(...)` in `std::panic::catch_unwind`, and reply `Outcome::Error("the mount
failed while it ran the request: …")`. In `list_registry`, when `send` returns the "ended" error,
fall back to `read_registry`.

### IN-06: A `root list` reply holds several copies of the registry at the same time

**File:** `crates/slicefs-cli/src/ctl.rs:239` and `crates/slicefs-cli/src/ctl.rs:628-634`.

**Issue:** `Op::List` holds these at the same time:

- a clone of the registry (`fs.meta().registry()`);
- `encode_checkpoint`, up to `MAX_CHECKPOINT_BYTES` = 32 MiB;
- its hex text (64 MiB);
- the JSON of the reply.

So one `root list` on a mount can use about 160 MiB at its peak in the daemon. The client holds
the body, the hex text, the decoded bytes and the `Registry`. The amount is limited, and it does
not grow with file size or file count. But it is a large peak per request on a store near the ref
limits.

**Fix:** Send the checkpoint as raw bytes in a second file (`<id>.res.bin`), or as base64.
Or document the peak.

---

_Reviewed: 2026-12-01T21:06:26Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: deep_
