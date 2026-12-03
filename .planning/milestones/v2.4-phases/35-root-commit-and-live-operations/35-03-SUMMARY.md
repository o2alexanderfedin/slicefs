---
phase: 35-root-commit-and-live-operations
plan: 03
subsystem: cli
tags: [ctl-spool, live-operations, flock, request-thread, online-offline, root-list, pin-list]
status: complete

requires:
  - phase: 35-02
    provides: run_locked (the offline driver after the lock), expiry notes returned
  - phase: 35-01
    provides: run_commit (offline root commit), the one mounted-store refusal text in lock_for_change
  - phase: 34
    provides: mount::start order (root lock after the switch), Started::stop, tag and pin mounts
provides:
  - "ctl.rs: the spool (Request/Response/Op/Reply/Outcome, JSON schema 1), prepare + start_server (thread slicefs-ctl), serve_once, server_live, send, registry, mode/Mode, not_online_yet"
  - "SliceFsFilesystem::stop_ctl (pub), set_ctl_thread; shutdown() joins the request thread after the flusher, before the gate and the final commit"
  - "mount::start: ctl::prepare right after the root lock (before any thread), ctl::start_server last; Started::stop calls stop_ctl first"
  - "header::try_lock_offline (Ok(None) = busy)"
  - "roots::list_registry: root list and pin list ask the mount when ctl/server.lock is held, else read the segments; never the store lock"
  - "each of the 8 changing commands starts with ctl::mode; Online gives ctl::not_online_yet(store, \"<group> <sub>\")"
affects: [35-04, 35-05, 35-06, 35-07, 35-08]

estimate:
  tokens: 110000
actuals:
  tokens: 15090
  tasks: 3
  commits: 2
plan_head_before: 052277d608f14a98d12fd1bd0baed693bb9e18da
plan_head_after: 1d70bad03f20ffef9c3ef91a54b3048f5acca75d

tech-stack:
  added: []
  patterns:
    - "Liveness of a mount = an exclusive flock on ctl/server.lock held by the request thread; a client probes it shared, once, no retry; never mount.lock"
    - "A mount thread that must not outlive the final commit keeps its handle and StopSignal in the file system and is joined inside shutdown()"
    - "A server start in two parts: the refusable part (dir, cleanup, lock) before any thread, the infallible-in-practice spawn last; a failed spawn calls Started::stop"
    - "A changing command: `let ctl::Mode::Offline(lock) = ctl::mode(store)? else { return Err(ctl::not_online_yet(store, \"cmd\")) };` then run_locked(store, &lock, decide, act)"

key-files:
  created:
    - crates/slicefs-cli/src/ctl.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs
  modified:
    - crates/slicefs-cli/src/lib.rs
    - crates/slicefs-cli/src/filesystem.rs
    - crates/slicefs-cli/src/mount.rs
    - crates/slicefs-cli/src/header.rs
    - crates/slicefs-cli/src/roots.rs
    - crates/slicefs-cli/src/pins.rs
    - crates/slicefs-cli/src/expiry.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/tests/root_commands_tests.rs
    - docs/user/roots.md
    - docs/user/limits.md
    - docs/design/store-format.md
    - docs/design/write-log.md

key-decisions:
  - "The ctl directory check, the cleanup and the server.lock flock run right after the root lock, before the expiry pass and before any thread (orchestrator amendment); only the spawn of slicefs-ctl comes after the flusher, the online GC and the commit timer; a failed spawn stops them through Started::stop"
  - "with_offline_store and lock_for_change are removed: ctl::mode does the store check, the header check (Want::Write) and the lock; run_locked is the offline driver; run_commit reads the header again (Want::Read) for RecoverOpts"
  - "The server checks that the id in the request body equals the file name (error reply otherwise); the client checks the schema and the id of the reply"
  - "A response carries `result: {ok: Reply} | {error: text}` and `notes`; the client prints the notes of an error reply before it returns the error"
  - "requirements-completed stays empty: LIVE-01 and LIVE-02 are complete only when 35-04..35-07 move the changing commands to the mount and add the read-only refusal"

patterns-established:
  - "Spool names are only `<RefId Display>.req`; a name that parses but does not display back (upper case, 32 hex digits) is ignored"

requirements-completed: []  # LIVE-01 and LIVE-02 stay open: only root list and pin list run on a mount now (35-04..35-07 finish them)

coverage:
  - id: D1
    description: "A writable mount makes ctl/ (0700) with server.lock; root list and pin list go to the mount and print the same JSON as offline after the unmount (mounted masked); no spool file stays"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#list_on_a_mounted_store_goes_to_the_mount"
        status: pass
    human_judgment: false
  - id: D2
    description: "The client stops when the server lock goes free before an answer, with the text that names the request file"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#the_client_stops_when_the_server_is_gone"
        status: pass
      - kind: unit
        ref: "crates/slicefs-cli/src/ctl.rs#send_with_no_server_stops_with_the_request_file"
        status: pass
    human_judgment: false
  - id: D3
    description: "Stale spool files are removed at mount start; a ctl file refuses the mount and leaves the store lock and the root lock free"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#stale_spool_files_are_removed_at_mount_start, a_ctl_file_refuses_the_mount"
        status: pass
    human_judgment: false
  - id: D4
    description: "shutdown() joins the request thread before the final commit; a stop with no shutdown joins it too; a tag mount starts only the request thread; a ro_compat mount makes no ctl/"
    requirement: LIVE-01
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#shutdown_stops_the_server_before_the_final_commit, a_stop_with_no_shutdown_joins_the_server"
        status: pass
      - kind: unit
        ref: "crates/slicefs-cli/src/mount.rs#a_tag_mount_starts_only_the_request_thread, ro_compat_mount_writes_nothing"
        status: pass
    human_judgment: false
  - id: D5
    description: "The server takes only valid request names and regular files, answers bad bodies (size, JSON, schema) with error replies, in ID order, and claims nothing after a shutdown"
    requirement: LIVE-01
    verification:
      - kind: unit
        ref: "crates/slicefs-cli/src/ctl.rs#serve_once_takes_only_request_names_and_files, bad_requests_get_an_error_reply, requests_are_answered_in_id_order, nothing_is_claimed_after_the_shutdown"
        status: pass
    human_judgment: false
  - id: D6
    description: "A changing command decides by the store lock, then the server lock: offline when free; the new in-use text when busy with no server; a crash leftover mount.lock does not decide; the interim text for each of the 8 commands on a mounted store, with no write"
    requirement: LIVE-02
    verification:
      - kind: integration
        ref: "crates/slicefs-cli/tests/ctl_spool_tests.rs#mode_is_offline_when_the_store_is_free, mode_is_in_use_when_an_offline_command_holds_the_lock, a_crash_leftover_mount_lock_does_not_decide, every_changing_command_on_a_mounted_store_gives_the_interim_text"
        status: pass
    human_judgment: false

duration: 39min
completed: 2026-12-01
---

# Phase 35 Plan 03: The ctl request spool and the online/offline choice Summary

**A mount of a writable store now runs one request thread (`slicefs-ctl`) that serves a file spool in `<store>/ctl/`. Its exclusive flock on `ctl/server.lock` is the sign of a live server. `root list` and `pin list` ask the mount through it. Each changing root and pin command decides by the store lock, then the server lock. On a mounted store it stops with an interim text that names the command.**

## Performance

- Duration: about 39 min (15:16 to 15:55 UTC). Most of it was the two workspace gates and the Docker gate.
- Tasks: 3 of 3 (the Task 3 docs are in the Task 1 and Task 2 commits; see the deviations)
- Files: 15 (2 created, 13 modified)

## Accomplishments

- `ctl.rs` (new):
  - The constants `CTL_DIR`, `SERVER_LOCK`, `POLL` (200 ms), `MAX_BODY` (1 MiB) and `SCHEMA` (1).
  - The serde types: `Request { schema, id, op }`, `Response { schema, id, result, notes }`, `Outcome::{Ok(Reply), Error(String)}`, `Op::List` and `Reply::Registry { checkpoint }` (the hex of `encode_checkpoint`).
  - The server:
    - `prepare(store)` makes `ctl/` with mode 0700 or sets that mode. It refuses a `ctl` that is not a directory, removes every entry except `server.lock`, and takes the exclusive flock with a 250 ms retry. `Unsupported` gives no lock (F4).
    - `start_server(fs, store, prepared)` spawns `slicefs-ctl`. The thread owns the lock file and drops it last.
    - `serve_once(dir, is_shut_down, handle)` takes the work of one poll.
  - The client:
    - `server_live(store)` opens the existing file only and makes one shared try.
    - `send(store, op)` has no time limit. It probes the server lock on each poll and gives the server-gone text.
    - `registry(store)` decodes the registry of the reply.
  - The choice: `mode(store)` gives `Offline(lock)` or `Online`, or the store-in-use error. `not_online_yet(store, cmd)` gives the interim refusal.
- `filesystem.rs`:
  - The field `ctl_thread` (`Rank::Short`) and `set_ctl_thread`.
  - `pub fn stop_ctl()`: it asserts that no ranked lock is held, stops and joins the thread, skips the join on its own thread, and does nothing on a second call.
  - `shutdown()` calls `stop_ctl()` after `stop_flusher()` and before `gate_shared()`.
- `mount.rs`:
  - `start` calls `ctl::prepare` right after the root lock, only for `Access::ReadWrite`. It calls `ctl::start_server` after the commit timer. A spawn error calls `started.stop()`.
  - The IN-01 comment is at the root lock.
  - `Started::stop` calls `fs.stop_ctl()` first.
  - The docs of `start` and `stop` are updated.
- `header::try_lock_offline`.
- `roots.rs`:
  - `list_registry` serves `root list` and `pin list`.
  - `lock_for_change` (the text match of IN-10) and `with_offline_store` are removed. `run_locked` has the driver doc.
  - The 8 changing commands (`root create|set|unset|clone|delete|commit` and `pin add|rm`) begin with `ctl::mode`.
- Tests: the new `tests/ctl_spool_tests.rs` has 10 tests. `ctl.rs` has 6 unit tests. In `mount.rs`, `a_tag_mount_starts_only_the_request_thread` leaves `ctl/` out of the tree compare and asserts the server lock. `ro_compat_mount_writes_nothing` asserts that the store has no `ctl`.

## Task Commits

1. Task 1 (tracer), with its docs: `6705f1d`, feat(35-03): the ctl request spool and its thread serve root list and pin list on a live mount
2. Task 2, with the Task 3 docs that it makes true: `1d70bad`, feat(35-03): every changing root and pin command decides online or offline by the store lock and the server lock

## TDD

- Task 1 RED: `cargo test -p slicefs-cli --test ctl_spool_tests` did not compile: E0599 "no method named `stop_ctl` found for struct `Arc<SliceFsFilesystem>`". GREEN: 6 passed. Then `--lib mount::tests` passed 57 and `mount_roots_tests` passed 26.
- Task 2 RED: the 4 new integration tests were added before the code. 2 of 10 failed. The test run printed only the panic locations, not the messages. In `mode_is_in_use_when_an_offline_command_holds_the_lock`, the exit code assert (line 325) passed and the text assert at line 326 (the new in-use text) failed. In `every_changing_command_on_a_mounted_store_gives_the_interim_text`, the exit code assert (line 374) passed for the first case (`root create`) and the text assert at line 375 (the interim text) failed. At that time `lock_for_change` printed its "later release" text, but the RED run did not show it. `mode_is_offline_when_the_store_is_free` and `a_crash_leftover_mount_lock_does_not_decide` passed before the change, as expected: the old path never read `mount.lock` either. The mutation checks below cover them. The `ctl.rs` unit tests were written together with `mode`, so they had no separate RED. GREEN: 10 passed. `--lib ctl` passed 6, `--lib roots` 7, `--lib expiry` 2, `root_commands_tests` 35, `root_commit_tests` 13 and `pin_expiry_tests` 28.
- Tracer gate: the Task 1 `<verify>` ran again inside the full workspace gate before the Task 1 commit. It passed (log: `target/35-03-t1-workspace.log`).

## Mutation checks (each restored, `cmp` OK)

| Mutation | Named test | Result |
|---|---|---|
| no `stop_ctl()` in `shutdown()` (join only in `Started::stop`) | shutdown_stops_the_server_before_the_final_commit | FAILED: "server.lock is free after shutdown" |
| `list_registry` without the server probe (`if false && ...`) | the_client_stops_when_the_server_is_gone | FAILED: "the client ended (exit status: 0) before it wrote a request" |
| no cleanup at start (`read_dir(..).take(0)`) | stale_spool_files_are_removed_at_mount_start | FAILED: "only server.lock stays" |
| a server also for `ReadOnly` access | ro_compat_mount_writes_nothing | FAILED: the store tree changed |
| `mode`: a `mount.lock` file makes it `Online` | a_crash_leftover_mount_lock_does_not_decide | FAILED: the interim text, not a new branch |
| `mode`: `Online` with no server probe (`None if true`) | mode_is_in_use_when_an_offline_command_holds_the_lock | FAILED: the interim text, not the in-use text |
| `request_id` accepts an ID that does not display back (`Some(id)`) | ctl::tests::serve_once_takes_only_request_names_and_files | FAILED: "no request may run" |

Order checks (awk on `mount.rs`): `RootLock::try_acquire(store_path, &owner` comes before `ctl::start_server(` (exit 0), and `ctl::prepare(store_path)` comes before `fs.start_flusher()` (exit 0). No runtime test can show "no thread after a refused start". The awk order check and `a_ctl_file_refuses_the_mount` (the locks are free afterwards) are the evidence.

## Gate results

- Before the Task 1 commit: `scripts/safety/clippy.sh` EXIT=0 (CLIPPY result=ok, UNSAFE result=ok). `cargo test --workspace` EXIT=0: 106 `test result: ok`, 0 FAILED. Logs: `target/35-03-t1-{clippy,workspace}.log`.
- Plan gate on the final tree (the Task 2 tree, `1d70bad`). Logs: `target/35-03-gate-{clippy,workspace,docker,smoke}.log`.
  - Clippy: EXIT=0 (CLIPPY result=ok, UNSAFE result=ok).
  - Workspace: EXIT=0, 106 `test result: ok`, 0 FAILED.
  - Docker `run.sh test`: EXIT=0, 107 ok (with the vendored fuser lib and the new `ctl_spool_tests`), 0 FAILED.
  - Docker `run.sh roots-smoke`: EXIT=0, 16 checks `ok`, no failure. The tag and temp mounts of the smoke now also start and stop the request thread under the Linux kernel. The one "error" line in the log is the expected EROFS of the `tag-write-error` check.

## Deviations from Plan

1. **[Orchestrator amendment, binding] The server start has two parts.** `ctl::prepare` (the directory check, the cleanup and the flock) runs right after the root lock, before the expiry pass, `SliceFsFilesystem::new` and every thread. `ctl::start_server` only spawns, after the commit timer. A refusal in `prepare` (for example a file named `ctl`) leaves no thread and frees every lock. The test `a_ctl_file_refuses_the_mount` shows this: after the refusal, `lock_offline` and the root lock are free, and `root create` works. A failed spawn calls `Started::stop` and returns the error `cannot start the request thread: {e}`. The docs give this order: `write-log.md` step 10, the store lock paragraph of `store-format.md`, the `ctl.rs` module doc and the doc of `start`.
2. **[Owner rule] Clippy and the workspace tests ran before each code commit.** That was so for both commits. The plan gate ran once, on the Task 2 tree. Its clippy and workspace parts ended before the `1d70bad` commit. Its Docker `test` and `roots-smoke` parts ended after the commit, and no file changed in between (the commit only recorded the tree that they ran on).
3. **[Owner rule: docs in the same commits] Task 3 has no commit of its own.** The Task 1 commit has the docs that Task 1 makes false: the lists, the threads of a tag mount, the server lock, the start order, the `List` helps and the module docs. The new section `## On a mounted store` came with Task 1, without the choice and the interim text. The Task 2 commit has the rest: "How a command chooses", the in-use and interim texts, the `root create`, `<ref>`, `root list`, `root commit` and pins paragraphs, `limits.md`, the `Root` and `Pin` group helps and the `pins.rs` module doc.
4. **[Rule 3] `with_offline_store` is removed, not changed.** The acceptance count (8 call sites of `not_online_yet(`) needs one refusal per command. After `ctl::mode` took the checks and the lock, `with_offline_store` would only call `run_locked`. Its test callers (`roots.rs`, `expiry.rs`) now call `run_locked(&store, &header::lock_offline(&store).unwrap(), ..)`. The 35-07 plan says "`with_offline_store` and `run_locked` stay". Read that as `run_locked` (see the handoff).
5. **[Rule 1 - test] `the_client_stops_when_the_server_is_gone` fails fast.** The first run of the list-probe mutation waited the whole 30 s deadline for a `.req`. The test now stops at once when the client ends before it writes a request.
6. **[Rule 2] Extra validation.** The server refuses a body whose `id` differs from the file name: `request {id} names the ID {other} in its body`. The client checks the schema and the ID of a reply. `from_hex` refuses non-hex characters, because `u8::from_str_radix` would accept `+f`.
7. **`root_commands_tests.rs:506` asserts the new in-use text.** The old text (with "later release") is gone.

## Doc changes

- `docs/user/roots.md`:
  - New `## On a mounted store`, before `## Expiry`, with these parts:
    - "How a command chooses", which quotes the in-use text;
    - "The lists";
    - "The request files", which quotes the `ctl` refusal text;
    - "When the mount ends first", which quotes the server-gone text and covers Ctrl-C and the join at the unmount;
    - "Files that a mount left";
    - "A store that this release can only read";
    - "The commands that run on a mounted store", which quotes the interim text.
  - Changed: the tag-mount item on threads, the `root list` lock sentence, the read-only mount paragraph in `root list`, the message block of `root create`, the `<ref>` paragraph, the `root commit` mounted-store sentence (it quotes the interim text with `root commit`), and the two `pin list` sentences and the pins paragraph.
- `docs/user/limits.md`: the no-`flock` case. No store lock and no server lock, so a root or pin command runs on the store next to the mount.
- `docs/design/store-format.md`: the `ctl/server.lock` paragraph in "Store lock" (the exclusive flock of the thread, the 250 ms retry, the shared probe with no retry, the kernel release, the stop before the final commit, no flock). Also "Read-only mode" (no `ctl/`, no request thread) and the tag/pin paragraph (`ctl/` and the request thread).
- `docs/design/write-log.md`: step 10 of "The order of a mount start", and the temp paragraph ("its online GC thread and its request server start after the root lock").
- `cli.rs`: the `Root` and `Pin` group helps and both `List` helps (checked with `slicefs root list --help`). Module docs of `roots.rs`, `pins.rs` and `ctl.rs`.
- No "-ing" verb forms in the new text. The two words that end in "ing" are the file name `<id>.running` and the noun "nothing". Every quoted text equals the code.

## Known Stubs

None. `Op` has only `List`, by design: 35-04..35-07 add one kind each.

## Threat Flags

None beyond the plan's register. Each of T-35-06 to T-35-12 has its mitigation in the code. Tests cover these: mode 0700 on a new `ctl/`; the `ctl` file refusal; names and symlinks; the body cap, bad JSON and the schema; stale requests; the join before the final commit; and a crash leftover `mount.lock`. T-35-13 (no flock) is documented in `limits.md`. The spool adds no owner (uid) check on the entries. Mode 0700 on `ctl/` is the gate; research V4 calls the uid check optional.

These paths have no test. The claims rest on the code only:
- the reset to 0700 of a `ctl/` that is already there with another mode;
- `cannot remove {path}: {e}` (a cleanup that fails);
- `{store}/ctl/server.lock is held by another process`;
- the no-flock branch (`Unsupported`: no lock);
- a failed spawn (`cannot start the request thread: {e}`, then `Started::stop`);
- the error reply when the `id` of the body differs from the file name;
- the client checks of a reply (schema, ID, hex, decode);
- T-35-12 (no request before the root lock): the awk order checks only, as the plan says.

## Handoff to the next plans

- 35-04 (online `root commit`):
  - Add `Op::Commit { .. }` and its `Reply`. Handle it in `ctl::handle`, which today matches only `Op::List`.
  - In `run_commit`, replace the `not_online_yet(store, "root commit")` branch with `ctl::send`.
  - The server calls the handler only when `fs.is_shut_down()` is false (checked before each claim). The handler still needs the `commit_unless_shut_down` form for a shutdown that starts during the request.
  - The read-only refusal (tag or pin mount) belongs in the handler: `fs.is_read_only()`.
- Notes go in `Response.notes`. The client prints them on stderr: `list_registry` for `Ok`, `take_response` for an error reply.
- `with_offline_store` no longer exists. The offline path of each command is `let ctl::Mode::Offline(lock) = ctl::mode(store)? else { .. }; run_locked(store, &lock, decide, act)`.
- `not_online_yet(` call sites: 8 (roots.rs: create, set, unset, clone, delete, commit; pins.rs: add, rm).
- A client can wait for ever in one case. If an unmount and a new mount both happen inside one 200 ms poll, the new start removes the request, and the new server lock looks live. 35-04 (the first command that changes the store through the spool) can fix this: `send` stops when none of `<id>.req`, `<id>.running` and `<id>.res` exists.
- The in-use text can mislead. If a user cannot open the `ctl/` (mode 0700) of a mount by another user, `server_live` is false, and the user gets "another command ... runs now" for a mounted store.
- The texts to keep in step with the docs: `ctl::mode` (in use), `ctl::not_online_yet` (interim), `ctl::send` (server gone), `ctl::prepare` (`ctl` is not a directory; server.lock held).

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/src/ctl.rs, crates/slicefs-cli/tests/ctl_spool_tests.rs
- FOUND commits: 6705f1d, 1d70bad (ancestors of HEAD); `git rev-list --count 052277d..HEAD` = 2
- Acceptance greps: `pub(crate) mod ctl` 1, `fn stop_ctl` 1, `stop_ctl` in mount.rs 1, awk root lock < `ctl::start_server(` exit 0, `fn a_tag_mount_starts_only_the_request_thread` 1, `fn the_client_stops_when_the_server_is_gone` 1, `fn try_lock_offline` 1, `contains("is in use")` in roots.rs 0, `later release` in roots.rs 0, `not_online_yet(` in roots.rs + pins.rs 8, `fn a_crash_leftover_mount_lock_does_not_decide` 1, `^## On a mounted store` 1, `server.lock` in roots.md 8, in store-format.md 1, `next to the mount` in limits.md 1, `ctl/` in write-log.md 2, `starts no flusher, no online GC and no commit timer` in roots.md 0, `change the store, so the store must not be mounted` in cli.rs 0, `a store that no mount holds` in cli.rs 2
- Commit trailers: both commits end with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`, and no commit names another model
